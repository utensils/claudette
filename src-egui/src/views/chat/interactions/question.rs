//! The question card: one question answers on a click or Enter; several
//! are walked one at a time with Back.

use std::collections::HashMap;

use egui::{Id, Key, Modifiers};

use super::actions::{self, Decision, Style};
use super::*;
use crate::i18n::{t as tr, tf};

const NS: &str = "chat";

/// The typed text, else the picked labels; `None` when neither.
fn answer(q: &Question, form: &PromptForm, i: usize) -> Option<String> {
    let typed = form
        .other
        .get(&i)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if let Some(typed) = typed {
        return Some(typed.to_owned());
    }
    let picked: Vec<&str> = form
        .selected
        .get(&i)
        .into_iter()
        .flatten()
        .filter_map(|&k| q.options.get(k).map(|o| o.0.as_str()))
        .collect();
    (!picked.is_empty()).then(|| picked.join(", "))
}

/// Answers keyed by question text; `None` while a required one is missing.
pub(super) fn collect_answers(
    questions: &[Question],
    form: &PromptForm,
) -> Option<HashMap<String, String>> {
    questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let a = answer(q, form, i).or_else(|| q.optional.then(String::new))?;
            Some((q.question.clone(), a))
        })
        .collect()
}

fn pick(form: &mut PromptForm, qi: usize, oi: usize, multi: bool) {
    form.other.remove(&qi);
    let v = form.selected.entry(qi).or_default();
    if !multi {
        *v = vec![oi];
    } else if let Some(at) = v.iter().position(|&x| x == oi) {
        v.remove(at);
    } else {
        v.push(oi);
    }
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    p: &PromptInfo,
    form: &mut PromptForm,
) -> Option<Reply> {
    let questions = parse_questions(&p.input);
    let total = questions.len();
    let wizard = total > 1;
    let at = form.current.min(total.saturating_sub(1));
    let q = questions.get(at)?;
    let last = at + 1 >= total;
    let open = !form.submitted;
    card_frame(ui, t, |ui| {
        // Set by a click or Enter that moves on (or sends).
        let mut next = false;
        card_label(ui, t, Some("?"), tr(NS, "agent_question_title"));
        if wizard {
            progress(ui, t, at + 1, total);
        }
        if let Some(h) = &q.header {
            let font = sans(12.0, Weight::SemiBold);
            wrapped_job(ui, job(&h.to_uppercase(), font, t.c.text_muted, 0.36, 18.6));
            ui.add_space(4.0);
        }
        let font = sans(14.0, Weight::Regular);
        wrapped_job(ui, job(&q.question, font, t.c.text_primary, 0., 14. * 1.6));
        ui.add_space(10.0);
        for (oi, (label, desc)) in q.options.iter().enumerate() {
            if oi > 0 {
                ui.add_space(6.0);
            }
            let sel = form.selected.get(&at).is_some_and(|v| v.contains(&oi));
            let key = id.with(("opt", at, oi));
            if option_button(ui, t, key, label, desc.as_deref(), sel) && open {
                pick(form, at, oi, q.multi);
                next = !q.multi;
            }
        }
        ui.add_space(14.0);
        // A lone question confirms several picks above the free text.
        let picked = form.selected.get(&at).is_some_and(|v| !v.is_empty());
        let mut confirmed = false;
        if !wizard && q.multi && picked {
            let confirm = [Decision {
                key: "confirm",
                label: tr(NS, "agent_question_submit_answer"),
                help: tr(NS, "agent_question_submit_answer"),
                style: Style::Primary,
            }];
            confirmed = actions::row(ui, t, id, &confirm, open).is_some();
            ui.add_space(14.0);
        }
        if !q.options.is_empty() {
            // The block margin above and the divider's own collapse.
            ui.add_space(-14.0);
            actions::divider(ui, t, tr(NS, "agent_question_or_type"));
        }
        let input = id.with(("other", at));
        let enter = ui.memory(|m| m.has_focus(input))
            && ui.input_mut(|i| {
                let plain = i.events.iter().any(|e| {
                    matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. }
                        if !modifiers.shift)
                });
                plain && i.consume_key(Modifiers::NONE, Key::Enter)
            });
        let other = form.other.entry(at).or_default();
        let hint = tr(NS, "agent_question_placeholder");
        if wizard {
            text_area(ui, t, input, other, hint);
            next |= enter;
        } else {
            // The lone field sends only what is typed in it (or skips).
            let typed = !other.trim().is_empty();
            let ready = typed || q.optional;
            let label = if q.optional && !typed {
                "agent_question_skip"
            } else {
                "agent_question_send"
            };
            let sent = freeform_row(
                ui,
                t,
                input,
                other,
                hint,
                id.with("submit"),
                tr(NS, label),
                ready && open,
            );
            let text = other.trim().to_owned();
            if (sent || enter) && open && (!text.is_empty() || q.optional) {
                return Some(Reply::Answers([(q.question.clone(), text)].into()));
            }
        }
        if !other.is_empty() {
            form.selected.remove(&at);
        }
        if wizard {
            ui.add_space(14.0);
            let current = answer(q, form, at);
            let label = if last {
                "agent_question_submit"
            } else if current.is_none() && q.optional {
                "agent_question_skip"
            } else {
                "agent_question_next"
            };
            let ready = current.is_some() || q.optional;
            let (back, forward) = nav(ui, t, id, at, tr(NS, label), open, ready && open);
            if back {
                form.current = at - 1;
                ui.request_repaint();
            }
            next |= forward;
        }
        // The choices above may have changed this frame.
        if !(next || confirmed) || !open || (answer(q, form, at).is_none() && !q.optional) {
            return None;
        }
        if !last {
            form.current = at + 1;
            ui.request_repaint();
            return None;
        }
        collect_answers(&questions, form).map(Reply::Answers)
    })
}

/// `.navRow`: Back on the left, Next / Submit on the right.
fn nav(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    at: usize,
    next: &str,
    open: bool,
    ready: bool,
) -> (bool, bool) {
    let back = tr(NS, "agent_question_back");
    let measure = |ui: &Ui, s: &str| {
        let font = sans(13., Weight::SemiBold);
        ui.painter()
            .layout_no_wrap(s.to_owned(), font, Color32::WHITE)
            .size()
            .x
            .ceil()
            + 38.
    };
    let (wb, wn) = (measure(ui, back), measure(ui, next));
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
    let button = |ui: &mut Ui, rect: Rect, key, label: &str, enabled, quiet| {
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(rect, id.with(key), sense);
        let over = enabled && response.hovered();
        let c = &t.c;
        let (fg, bg, border) = if quiet {
            (
                if over { c.text_primary } else { c.text_muted },
                if over {
                    c.hover_bg_subtle
                } else {
                    Color32::TRANSPARENT
                },
                c.divider,
            )
        } else {
            let bg = tint(t, if over { 46 } else { 20 });
            (c.accent_primary, bg, tint(t, 64))
        };
        let k = if enabled { 1. } else { 0.3 };
        ui.painter().rect(
            rect,
            radius(8.),
            bg.gamma_multiply(k),
            Stroke::new(1., border.gamma_multiply(k)),
            StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            sans(13., Weight::SemiBold),
            fg.gamma_multiply(k),
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
        enabled
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
    };
    let left = Rect::from_min_size(area.min, vec2(wb, 34.));
    let right = Rect::from_min_size(pos2(area.right() - wn, area.top()), vec2(wn, 34.));
    (
        button(ui, left, "back", back, at > 0 && open, true),
        button(ui, right, "submit", next, ready, false),
    )
}

/// "2 of 3" and its bar.
fn progress(ui: &mut Ui, t: &ThemeTokens, current: usize, total: usize) {
    let text = tf(
        NS,
        "agent_question_progress",
        &[("current", &current), ("total", &total)],
    );
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 13.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            let font = sans(11.0, Weight::SemiBold);
            ui.label(egui::RichText::new(text).font(font).color(t.c.text_muted));
            let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.), Sense::hover());
            let bar = Rect::from_center_size(slot.center(), vec2(slot.width(), 3.));
            ui.painter().rect_filled(bar, 2, t.c.hover_bg);
            let mut fill = bar;
            fill.set_width(bar.width() * current as f32 / total as f32);
            ui.painter().rect_filled(fill, 2, t.c.accent_primary);
        });
    });
    ui.add_space(14.);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::PromptKind;
    use serde_json::json;

    fn prompt(questions: serde_json::Value) -> PromptInfo {
        PromptInfo {
            tool_use_id: "q".into(),
            tool_name: "AskUserQuestion".into(),
            kind: PromptKind::Question,
            via_mcp: false,
            input: json!({ "questions": questions }),
        }
    }

    struct Card {
        ctx: egui::Context,
        prompt: PromptInfo,
        form: PromptForm,
    }

    impl Card {
        fn new(questions: serde_json::Value) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::theme::fonts::definitions());
            Card {
                ctx,
                prompt: prompt(questions),
                form: PromptForm::default(),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Option<Reply> {
            let theme = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
            let mut reply = None;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let id = Id::unique("card");
            let mut out = self.ctx.run_ui(input, |ui| {
                reply = reply
                    .take()
                    .or(show(ui, &theme, id, &self.prompt, &mut self.form));
            });
            out.textures_delta.clear();
            reply
        }

        fn click(&mut self, key: impl std::hash::Hash + std::fmt::Debug) -> Option<Reply> {
            self.frame(vec![]);
            self.frame(vec![]);
            let pos = self
                .ctx
                .read_response(Id::unique("card").with(key))
                .expect("widget")
                .rect
                .center();
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let first = self.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            first.or(self.frame(vec![button(false)]))
        }
    }

    fn answers(reply: Option<Reply>) -> HashMap<String, String> {
        match reply {
            Some(Reply::Answers(a)) => a,
            _ => panic!("no answers"),
        }
    }

    #[test]
    fn several_questions_go_one_at_a_time_and_an_optional_one_can_be_skipped() {
        let mut card = Card::new(json!([
            { "question": "Which?", "options": ["a", "b"] },
            { "question": "Why?", "optional": true, "options": [] },
        ]));
        // Required and unanswered: the button does nothing.
        assert!(card.click("submit").is_none());
        assert_eq!(card.form.current, 0);
        assert!(card.click(("opt", 0usize, 1usize)).is_none());
        assert_eq!(card.form.current, 1);
        let sent = answers(card.click("submit"));
        assert_eq!((sent["Which?"].as_str(), sent["Why?"].as_str()), ("b", ""));
    }

    #[test]
    fn one_single_select_question_answers_on_click() {
        let mut card = Card::new(json!([{ "question": "Go?", "options": ["yes", "no"] }]));
        assert_eq!(answers(card.click(("opt", 0usize, 0usize)))["Go?"], "yes");
    }

    #[test]
    fn enter_sends_the_typed_answer_and_shift_enter_does_not() {
        let mut card = Card::new(json!([{ "question": "Why?", "options": [] }]));
        let input = Id::unique("card").with(("other", 0usize));
        card.frame(vec![]);
        card.ctx.memory_mut(|m| m.request_focus(input));
        card.frame(vec![egui::Event::Text("because".into())]);
        let enter = |shift| egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                shift,
                ..Default::default()
            },
        };
        assert!(card.frame(vec![enter(true)]).is_none());
        assert_eq!(answers(card.frame(vec![enter(false)]))["Why?"], "because");
    }
}
