//! Split the available chat column between history and the composer.
use super::{composer, transcript};
use crate::state::AppState;
use crate::views::Cx;
use egui::{Ui, vec2};
pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, ws: &str, cs: &str) {
    ui.spacing_mut().item_spacing.y = 0.;
    crate::env_state::banner(ui, s, cx.t, ws);
    let layout = composer::measure(ui, s, cx.t, ws, cs);
    let available = (ui.available_height() - layout.height()).max(0.);
    let pills = super::workflow::Pills::collect(ui, s, cs);
    let strip = pills.height(available);
    let agents = super::agents_button::Summary::of(s, ws);
    let button = agents.height(available - strip - 60.);
    let h = available - strip - button;
    if h > 0. {
        ui.allocate_ui(vec2(ui.available_width(), h), |ui| {
            // Keep the transcript slot at its full height even when an empty
            // or loading state draws less than `h`, so the composer stays
            // pinned to the bottom edge.
            ui.set_min_height(h);
            ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
            transcript::show(ui, s, cx, ws, cs);
        });
    }
    pills.show(ui, cx.t, cs, strip);
    agents.show(ui, s, cx.t, button);
    composer::show(ui, s, cx, ws, cs, layout);
    transcript::gallery::overlays(ui.ctx(), s, cx, cs);
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{PromptInfo, PromptKind, Reply};
    use crate::state::{Action, LiveTurn};
    use egui::pos2;
    use egui::{Event, Id, Pos2, Rect};
    use serde_json::{Value, json};

    struct App {
        ctx: egui::Context,
        s: AppState,
        screen: egui::Vec2,
        clock: f64,
    }

    fn prompt(id: &str, kind: PromptKind, tool: &str, input: Value) -> PromptInfo {
        PromptInfo {
            tool_use_id: id.into(),
            tool_name: tool.into(),
            kind,
            via_mcp: false,
            input,
        }
    }

    fn question() -> PromptInfo {
        let input = json!({"questions":[{"question":"Which color?","header":"Color","options":[
            {"label":"Green","description":"Reply with Green"},{"label":"Blue"}]}]});
        prompt("q", PromptKind::Question, "AskUserQuestion", input)
    }

    fn id(tool_use_id: &str) -> Id {
        Id::unique(("prompt", "cs", tool_use_id))
    }

    impl App {
        fn new(screen: egui::Vec2, p: PromptInfo) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::theme::fonts::definitions());
            let mut s = AppState::default();
            s.agents.add_prompt("w".into(), "cs".into(), p);
            Self {
                ctx,
                s,
                screen,
                clock: 0.,
            }
        }

        fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
            let themes = crate::theme::ThemeRegistry::load();
            let tokens = themes.get(crate::theme::DEFAULT_DARK);
            self.ctx
                .global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
            let cx = Cx {
                t: &tokens,
                chrome: crate::ui::panel_header::Chrome {
                    mac_overlay: false,
                    left_sidebar_open: true,
                    zoom: 1.,
                },
                themes: &themes,
                appearance: &Default::default(),
                db_path: std::path::Path::new(""),
                version: "test",
            };
            self.clock += 0.2;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
                time: Some(self.clock),
                events,
                ..Default::default()
            };
            let s = &mut self.s;
            let mut out = self.ctx.run_ui(input, |ui| show(ui, s, &cx, "w", "cs"));
            out.textures_delta.clear();
            out
        }

        fn settle(&mut self) -> egui::FullOutput {
            for _ in 0..4 {
                self.frame(vec![]);
            }
            self.frame(vec![])
        }

        fn rect(&self, key: Id) -> Rect {
            self.ctx.read_response(key).expect("widget").rect
        }

        fn click(&mut self, pos: Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![Event::PointerMoved(pos), button(true)]);
            self.frame(vec![button(false)]);
            self.settle();
        }

        fn scroll(&mut self, dy: f32) {
            let at = pos2(self.screen.x / 2., 60.);
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., dy),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Default::default(),
            }]);
            for _ in 0..30 {
                self.frame(vec![]);
            }
        }

        fn replies(&mut self) -> Vec<Reply> {
            std::mem::take(&mut self.s.actions)
                .into_iter()
                .filter_map(|a| match a {
                    Action::Reply { reply, .. } => Some(reply),
                    _ => None,
                })
                .collect()
        }

        fn history(&mut self, n: usize) {
            let text = "An earlier reply that takes a little room.\n\n".repeat(n);
            let mut turn = LiveTurn::new("w".into());
            turn.segments.push(crate::state::LiveSegment::Text(text));
            self.s.live.insert("cs".into(), turn);
        }
    }

    fn texts(out: &egui::FullOutput) -> Vec<String> {
        out.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(g) if c.clip_rect.intersects(g.visual_bounding_rect()) => {
                    Some(g.galley.text().to_owned())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_card_is_the_transcripts_last_row_and_scrolls_with_it() {
        let mut app = App::new(vec2(700., 500.), question());
        app.history(30);
        app.settle();
        let option = id("q").with(("opt", 0usize, 0usize));
        let editor = app.rect(composer::editor_id("cs"));
        let before = app.rect(option);
        assert!(before.bottom() < editor.top(), "{before:?}");
        // Scrolled up, it leaves the view with the messages.
        app.scroll(600.);
        let after = app.rect(option);
        assert!(after.top() > before.top() + 500., "{before:?} {after:?}");
    }

    #[test]
    fn a_new_card_is_followed_at_the_end_but_does_not_pull_a_reader_down() {
        let mut app = App::new(vec2(700., 500.), question());
        let p = app.s.agents.prompts.remove("cs").unwrap().remove(0);
        app.history(30);
        app.settle();
        app.s
            .agents
            .add_prompt("w".into(), "cs".into(), p.info.clone());
        app.settle();
        let submit = id("q").with("submit");
        assert!(app.rect(submit).bottom() < app.rect(composer::editor_id("cs")).top());

        app.s.agents.prompts.clear();
        app.settle();
        app.scroll(600.);
        app.s.agents.add_prompt("w".into(), "cs".into(), p.info);
        app.settle();
        assert!(app.rect(submit).top() > 500., "{:?}", app.rect(submit));
    }

    #[test]
    fn the_timer_is_hidden_while_the_turn_waits_on_the_user() {
        let mut app = App::new(vec2(700., 800.), question());
        app.history(1);
        assert!(!texts(&app.settle()).iter().any(|t| t == "0s" || t == "1s"));
        // A subagent's request leaves the turn running.
        app.s.agents.prompts.clear();
        let mut input = question().input;
        input["subagent_run_id"] = json!("worker-7");
        let child = prompt("c", PromptKind::Question, "AskUserQuestion", input);
        app.s.agents.add_prompt("w".into(), "cs".into(), child);
        app.s.live.get_mut("cs").unwrap().started = std::time::Instant::now();
        let shown = texts(&app.settle());
        assert!(shown.iter().any(|t| t == "worker-7"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "0s"), "{shown:?}");
        // Claude may name the worker by the call that started it.
        let mut run = crate::tasks::tests::row("agent-1", None, "needs_approval");
        run.native.tool_use_id = Some("worker-7".into());
        run.native.assignment = Some("Audit the login".into());
        app.s.agents.subagents.insert("cs".into(), vec![run]);
        let shown = texts(&app.settle());
        assert!(shown.iter().any(|t| t == "Audit the login"), "{shown:?}");
    }

    #[test]
    fn typing_keeps_its_focus_and_text_across_frames_and_scrolling() {
        let mut app = App::new(vec2(700., 500.), question());
        app.history(30);
        app.settle();
        let field = id("q").with(("other", 0usize));
        app.click(app.rect(field).center());
        app.frame(vec![Event::Text("tea".into())]);
        app.settle();
        app.scroll(600.);
        app.frame(vec![Event::Text("l".into())]);
        app.settle();
        assert_eq!(app.s.agents.forms["q"].other[&0], "teal");
        assert!(app.ctx.memory(|m| m.has_focus(field)));
    }

    #[test]
    fn one_click_sends_one_reply() {
        let mut app = App::new(vec2(700., 700.), question());
        app.settle();
        app.click(app.rect(id("q").with(("opt", 0usize, 1usize))).center());
        assert_eq!(
            app.replies(),
            [Reply::Answers(
                [("Which color?".into(), "Blue".into())].into()
            )]
        );

        let input = json!({"codexPlanContent":"## A plan"});
        let plan = prompt("p", PromptKind::Plan, "ExitPlanMode", input);
        let mut app = App::new(vec2(700., 700.), plan);
        app.settle();
        assert!(
            app.ctx
                .read_response(id("p").with("accept-edits"))
                .is_none()
        );
        app.click(app.rect(id("p").with("approve")).center());
        assert_eq!(
            app.replies(),
            [Reply::Plan {
                approved: true,
                accept_edits: false,
                feedback: None,
            }]
        );
    }

    #[test]
    fn cards_fit_a_300pt_pane_and_every_decision_stays_reachable() {
        let plan = json!({"codexPlanContent":"## A long plan\n\n- Step\n".repeat(60),
            "allowedPrompts":[{"tool":"Bash","prompt":"run the whole test suite and report"}]});
        let approval = json!({"command":"printf lots\n".repeat(60),
            "acpMethod":"session/request_permission","acpOptions":[
            {"kind":"allow_once","optionId":"only","name":"Allow this one command"},
            {"kind":"allow_always","optionId":"all","name":"Allow every command in this directory"}]});
        for (p, keys) in [
            (question(), vec!["submit"]),
            (
                prompt("q", PromptKind::Plan, "ExitPlanMode", plan),
                vec!["approve", "revise", "view", "copy"],
            ),
            (
                prompt(
                    "q",
                    PromptKind::Permission,
                    "CodexCommandApproval",
                    approval,
                ),
                vec!["once", "always", "deny"],
            ),
        ] {
            let mut app = App::new(vec2(300., 560.), p);
            app.s.agents.forms.entry("q".into()).or_default().show_plan = true;
            app.s.composer("cs").text = "Unsent draft".into();
            app.settle();
            // The last decision is in view at the end; every one fits across.
            let editor = app.rect(composer::editor_id("cs"));
            let last = keys.iter().rev().find(|k| !matches!(**k, "view" | "copy"));
            let last = app.rect(id("q").with(last.unwrap()));
            assert!(last.bottom() < editor.top(), "{last:?} {editor:?}");
            for key in keys {
                let r = app.rect(id("q").with(key));
                assert!(r.left() >= 0. && r.right() <= 300., "{key} {r:?}");
            }
            assert_eq!(app.s.composer("cs").text, "Unsent draft");
        }
    }

    #[test]
    fn leaving_the_terminal_by_key_focuses_the_composer() {
        let mut app = App::new(vec2(600., 640.), question());
        app.s.agents.prompts.clear();
        app.settle();
        app.s.selected_workspace = Some("w".into());
        app.s.panes.insert("w".into(), crate::state::Pane::Terminal);
        let cmd = crate::keymap::ShellCmd::TerminalFocusChat;
        composer::refocus_after(&app.ctx, &app.s, &cmd);
        app.s.panes.insert("w".into(), crate::state::Pane::Chat);
        app.settle();
        let editor = composer::editor_id("cs");
        assert!(app.ctx.memory(|m| m.has_focus(editor)));
    }

    #[test]
    fn composer_stays_pinned_to_bottom_during_empty_and_loading_states() {
        let mut app = App::new(vec2(600., 640.), question());
        app.s.agents.prompts.clear();
        // Unloaded/loading transcript (e.g. initial load) and archived empty
        // state must never collapse the transcript slot and pull the composer up.
        app.s.transcripts.entry("cs".into()).or_default().loading = true;
        app.settle();
        let editor = app.rect(composer::editor_id("cs"));
        assert!(
            editor.top() > 400.0,
            "composer pulled upward during loading: {editor:?}"
        );
    }
}
