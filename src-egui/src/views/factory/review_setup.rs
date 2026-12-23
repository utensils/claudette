//! The review loop's controls, "Describe it" for the recipe, and the one-task override.

use claudette::factory::recipe::SkillLookup;
use claudette::factory::review_loop::{self, DescribeResult};
use claudette::model::factory::FindingPriority;
use claudette::model::factory_review_loop::{
    FixMode, LoopScope, LoopThen, MAX_AUTO_ROUNDS, Rereview, ReviewLoop, StopRule, all_stop_rules,
};
use claudette::model::{PromptSource, Recipe, RecipeAgent, RecipeRole, RoleKind};
use egui::{Id, Ui, vec2};
use serde_json::{Map, Value, json};

use crate::backend::factory::FactoryCmd;
use crate::factory_state::FactoryAction;
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::ui::primitives::{Button, label, radius, segmented, switch, text};

use super::{act, chip, para, text_area};

const NS: &str = "factoryLoop";

/// One labelled choice between an enum's known values. A value a newer app
/// wrote leaves nothing selected and is kept until another is picked.
fn choice<T: Clone + PartialEq>(
    ui: &mut Ui,
    t: &ThemeTokens,
    title: &'static str,
    value: &mut T,
    options: &[(T, &'static str)],
) {
    label(ui, text(tr(NS, title), Type::Micro, t.c.text_muted));
    ui.add_space(2.);
    let mut index = options
        .iter()
        .position(|o| o.0 == *value)
        .unwrap_or(options.len());
    let labels: Vec<(usize, &str)> = options
        .iter()
        .enumerate()
        .map(|(i, o)| (i, tr(NS, o.1)))
        .collect();
    pick(ui, t, &mut index, &labels);
    if let Some(o) = options.get(index) {
        *value = o.0.clone();
    }
    ui.add_space(8.);
}

/// A segmented control, or wrapped choices where a pane is too narrow for one.
fn pick(ui: &mut Ui, t: &ThemeTokens, value: &mut usize, options: &[(usize, &str)]) {
    if ui.available_width() >= 440. {
        segmented(ui, t, value, options);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for (index, name) in options {
            ui.selectable_value(value, *index, *name);
        }
    });
}

fn blocking_choice(b: &[FindingPriority]) -> usize {
    use FindingPriority::{P0, P1, P2, P3};
    let same =
        |want: &[FindingPriority]| b.len() == want.len() && want.iter().all(|p| b.contains(p));
    if same(&[P0, P1]) {
        0
    } else if same(&[P0, P1, P2, P3]) {
        1
    } else {
        2
    }
}

/// The loop's policy as plain controls.
fn editor(ui: &mut Ui, t: &ThemeTokens, l: &mut ReviewLoop) {
    label(
        ui,
        text(tr(NS, "loop.title"), Type::BodyStrong, t.c.text_primary),
    );
    ui.add_space(6.);
    choice(
        ui,
        t,
        "fix.label",
        &mut l.fix,
        &[
            (FixMode::SameSession, "fix.same_session"),
            (FixMode::Fresh, "fix.fresh"),
        ],
    );
    para(ui, tr(NS, "fix.hint"), Type::Caption, t.c.text_dim);
    ui.add_space(8.);
    label(
        ui,
        text(tr(NS, "rounds.label"), Type::Micro, t.c.text_muted),
    );
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        if Button::new("\u{2212}")
            .enabled(l.auto_rounds > 1)
            .show(ui, t)
            .on_hover_text(tr(NS, "rounds.fewer"))
            .clicked()
        {
            l.auto_rounds -= 1;
        }
        label(
            ui,
            text(l.auto_rounds.to_string(), Type::Body, t.c.text_primary),
        );
        if Button::new("+")
            .enabled(l.auto_rounds < MAX_AUTO_ROUNDS)
            .show(ui, t)
            .on_hover_text(tr(NS, "rounds.more"))
            .clicked()
        {
            l.auto_rounds += 1;
        }
    });
    ui.add_space(8.);
    choice(
        ui,
        t,
        "then.label",
        &mut l.then,
        &[
            (LoopThen::Ask, "then.ask"),
            (LoopThen::Stop, "then.stop"),
            (LoopThen::Continue, "then.continue"),
        ],
    );
    label(
        ui,
        text(tr(NS, "blocking.label"), Type::Micro, t.c.text_muted),
    );
    ui.add_space(2.);
    let mut blocking = blocking_choice(&l.blocking);
    let before = blocking;
    // A list the two choices don't cover is shown as written.
    let custom = l
        .blocking
        .iter()
        .map(|p| json!(p).as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    let mut options = vec![(0, tr(NS, "blocking.p0p1")), (1, tr(NS, "blocking.any"))];
    if before == 2 {
        let shown = if custom.is_empty() {
            tr(NS, "blocking.none")
        } else {
            &custom
        };
        options.push((2, shown));
    }
    pick(ui, t, &mut blocking, &options);
    ui.add_space(8.);
    if blocking != before && blocking < 2 {
        use FindingPriority::{P0, P1, P2, P3};
        l.blocking = if blocking == 0 {
            vec![P0, P1]
        } else {
            vec![P0, P1, P2, P3]
        };
    }
    choice(
        ui,
        t,
        "rereview.label",
        &mut l.rereview,
        &[
            (Rereview::Delta, "rereview.delta"),
            (Rereview::Full, "rereview.full"),
        ],
    );
    label(ui, text(tr(NS, "stop.label"), Type::Micro, t.c.text_muted));
    for rule in all_stop_rules() {
        let key = match rule {
            StopRule::FixOutgrowsChange => "stop.fix_outgrows_change",
            StopRule::FindingsOnFixCode => "stop.findings_on_fix_code",
            StopRule::PreexistingP0 => "stop.preexisting_p0",
            StopRule::Unknown(_) => continue,
        };
        let mut on = l.stop_early.contains(&rule);
        if ui.checkbox(&mut on, tr(NS, key)).changed() {
            l.stop_early.retain(|r| *r != rule);
            if on {
                l.stop_early.push(rule);
            }
        }
    }
    ui.add_space(8.);
    choice(
        ui,
        t,
        "scope.label",
        &mut l.applies_to,
        &[
            (LoopScope::EveryTask, "scope.every_task"),
            (LoopScope::RiskyOnly, "scope.risky_only"),
        ],
    );
    para(ui, tr(NS, "scope.hint"), Type::Caption, t.c.text_dim);
    let unknown = unknown_values(l);
    if !unknown.is_empty() {
        let line = tf(NS, "unknown_value", &[("values", &unknown.join(", "))]);
        para(ui, line, Type::Caption, t.c.text_dim);
    }
}

/// Values a newer app wrote, which the controls keep but can't show.
fn unknown_values(l: &ReviewLoop) -> Vec<String> {
    [
        (json!(l.fix), ["same_session", "fresh"].as_slice()),
        (json!(l.then), &["ask", "stop", "continue"]),
        (json!(l.rereview), &["delta", "full"]),
        (json!(l.applies_to), &["every_task", "risky_only"]),
    ]
    .into_iter()
    .filter_map(|(value, known)| value.as_str().map(|v| (v.to_owned(), known)))
    .filter(|(v, known)| !known.contains(&v.as_str()))
    .map(|(v, _)| v)
    .collect()
}

/// "Describe it" reads without the project's skill list; the recipe's own
/// prompt check names any command or skill the project lacks.
struct Unchecked;

impl SkillLookup for Unchecked {
    fn has_skill(&self, _: &str) -> bool {
        true
    }
}

#[derive(Clone, Default)]
struct Describe {
    text: String,
    result: Option<DescribeResult>,
    answers: Vec<(String, String)>,
    applied: bool,
}

/// The loop with the owner's answers to the open questions folded in.
fn answered(mut l: ReviewLoop, answers: &[(String, String)]) -> ReviewLoop {
    for (field, value) in answers {
        match field.as_str() {
            "auto_rounds" => l.auto_rounds = value.parse().unwrap_or(l.auto_rounds),
            "then" => l.then = LoopThen::parse(value),
            "rereview" => l.rereview = Rereview::parse(value),
            "blocking" => {
                let list: Vec<FindingPriority> = value
                    .split(',')
                    .filter_map(|p| serde_json::from_value(p.trim().to_uppercase().into()).ok())
                    .collect();
                if !list.is_empty() {
                    l.blocking = list;
                }
            }
            _ => {}
        }
    }
    l
}

fn describe_box(ui: &mut Ui, t: &ThemeTokens, recipe: &mut Recipe, id: Id) {
    let mut d: Describe = ui.data(|x| x.get_temp(id)).unwrap_or_default();
    label(
        ui,
        text(tr(NS, "describe.title"), Type::BodyStrong, t.c.text_primary),
    );
    ui.add_space(8.);
    para(ui, tr(NS, "describe.label"), Type::Caption, t.c.text_muted);
    ui.add_space(4.);
    let w = ui.available_width();
    let before = d.text.clone();
    text_area(
        ui,
        t,
        &mut d.text,
        tr(NS, "describe.placeholder"),
        id.with("text"),
        4,
        w,
    );
    if d.text != before {
        d.result = None;
        d.applied = false;
    }
    ui.add_space(8.);
    let mut read = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8., 4.);
        read = Button::primary(tr(NS, "describe.read"))
            .small()
            .enabled(!d.text.trim().is_empty())
            .show(ui, t)
            .clicked();
        label(
            ui,
            text(tr(NS, "describe.hint"), Type::Caption, t.c.text_dim),
        );
    });
    if read {
        let result = review_loop::describe_and_normalize(
            d.text.trim(),
            &super::harness::registry(ui).catalog(),
            &Unchecked,
        );
        d.answers = result
            .described
            .open_questions
            .iter()
            .map(|q| (q.field.clone(), q.default.clone()))
            .collect();
        d.result = Some(result);
        d.applied = false;
    }
    if d.applied {
        para(
            ui,
            tr(NS, "describe.applied"),
            Type::Caption,
            t.c.text_muted,
        );
    }
    let mut apply = false;
    if let Some(r) = &d.result {
        if !r.described.understood.is_empty() {
            para(
                ui,
                tr(NS, "describe.read_as"),
                Type::Caption,
                t.c.text_muted,
            );
            for line in &r.described.understood {
                para(
                    ui,
                    format!("• {}", line.text),
                    Type::Caption,
                    t.c.text_primary,
                );
            }
        }
        for q in &r.described.open_questions {
            para(ui, q.text.clone(), Type::Caption, t.c.text_primary);
            let Some((_, answer)) = d.answers.iter_mut().find(|a| a.0 == q.field) else {
                continue;
            };
            ui.horizontal_wrapped(|ui| {
                for option in &q.options {
                    let key = match (q.field.as_str(), option.as_str()) {
                        ("blocking", "P0,P1") => "blocking.p0p1".to_string(),
                        ("blocking", "P0,P1,P2,P3") => "blocking.any".to_string(),
                        ("then" | "rereview", o) => format!("{}.{o}", q.field),
                        _ => String::new(),
                    };
                    let shown = crate::i18n::try_t(NS, &key).unwrap_or(option);
                    if ui.selectable_label(answer == option, shown).clicked() {
                        *answer = option.clone();
                    }
                }
            });
        }
        for line in &r.described.added {
            para(
                ui,
                format!("{}: {}", tr(NS, "describe.added"), line.text),
                Type::Caption,
                t.c.accent_warning,
            );
        }
        for issue in &r.described.issues {
            let color = if issue.is_warning() {
                t.c.text_muted
            } else {
                t.c.accent_warning
            };
            para(
                ui,
                super::model::recipe_issue_text(issue),
                Type::Caption,
                color,
            );
        }
        apply = Button::new(tr(NS, "describe.apply"))
            .small()
            .enabled(r.patch.is_some())
            .show(ui, t)
            .clicked();
        if r.patch.is_none() {
            para(ui, tr(NS, "describe.no_patch"), Type::Caption, t.c.text_dim);
        }
    }
    if apply && let Some(mut patch) = d.result.take().and_then(|r| r.patch) {
        patch.review_loop = patch.review_loop.map(|l| answered(l, &d.answers));
        review_loop::apply_patch(recipe, &patch);
        d.applied = true;
    }
    ui.data_mut(|x| x.insert_temp(id, d));
}

/// The recipe's loop: on/off, "Describe it" and the controls, on the first
/// review role.
pub(super) fn recipe_section(ui: &mut Ui, t: &ThemeTokens, recipe: &mut Recipe, salt: &str) {
    let Some(i) = recipe.roles.iter().position(|r| r.kind == RoleKind::Review) else {
        return;
    };
    crate::ui::primitives::surface(ui, t, crate::ui::primitives::Level::Raised, 16.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut on = recipe.roles[i].review_loop.is_some();
        ui.horizontal(|ui| {
            label(
                ui,
                text(tr(NS, "section.title"), Type::BodyStrong, t.c.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if switch(ui, t, &mut on)
                    .on_hover_text(tr(NS, "switch.label"))
                    .changed()
                {
                    recipe.roles[i].review_loop = on.then(ReviewLoop::default);
                }
            });
        });
        ui.add_space(12.);
        let hint = if on {
            "switch.on_hint"
        } else {
            "switch.off_hint"
        };
        para(ui, tr(NS, hint), Type::Caption, t.c.text_muted);
        if let Some(said) = recipe.roles[i]
            .review_loop
            .as_ref()
            .and_then(|l| l.described_as.as_deref())
        {
            let line = tf(NS, "described_as", &[("text", &said)]);
            para(ui, line, Type::Caption, t.c.text_dim);
        }
        ui.add_space(12.);
        egui::Frame::NONE
            .stroke(egui::Stroke::new(1., t.c.divider))
            .corner_radius(radius(t.radii.md))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                describe_box(ui, t, recipe, Id::unique(("describe-loop", salt)));
            });
        ui.add_space(12.);
        // Switched off, the controls stay in view but refuse edits.
        match &mut recipe.roles[i].review_loop {
            Some(l) => editor(ui, t, l),
            None => {
                ui.add_enabled_ui(false, |ui| editor(ui, t, &mut ReviewLoop::default()));
            }
        }
        copy_block(ui, t, &recipe.roles[i], Id::unique(("copy-loop", salt)));
    });
    ui.add_space(12.);
}

/// The review role as `.claudette.json`'s `factory.review` shorthand
/// (`claudetteReviewJson`).
fn review_json(role: &RecipeRole) -> String {
    let mut review = Map::new();
    let reviewers = role.agents.iter().map(|a| member(a, a.prompt.as_ref()));
    review.insert("reviewers".into(), reviewers.collect::<Vec<_>>().into());
    if let Some(m) = &role.merge {
        review.insert("merge".into(), member(&m.agent, Some(&m.prompt)));
    }
    if let Some(l) = &role.review_loop {
        review.insert("fix".into(), json!(l.fix));
        let then = match l.then {
            LoopThen::Ask => json!("ask_each_round"),
            LoopThen::Stop => json!("stop_and_ask"),
            LoopThen::Continue => json!("accept"),
            _ => json!(l.then),
        };
        let mut out = json!({
            "auto_rounds": l.auto_rounds,
            "then": then,
            "blocking": l.blocking,
            "rereview": l.rereview,
            "stop_early": l.stop_early,
        });
        if l.applies_to != LoopScope::EveryTask {
            out["applies_to"] = json!(l.applies_to);
        }
        if let Some(d) = l.described_as.as_deref().filter(|d| !d.is_empty()) {
            out["described_as"] = d.into();
        }
        review.insert("loop".into(), out);
    }
    let file = json!({ "factory": { "review": review } });
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

/// A reviewer or the merge run, as the shorthand writes it.
fn member(a: &RecipeAgent, prompt: Option<&PromptSource>) -> Value {
    let set = |v: &Option<String>| v.clone().filter(|v| !v.is_empty());
    let mut out = Map::new();
    if let Some(backend) = set(&a.backend_id) {
        let name = match backend.as_str() {
            "anthropic" => "claude-code".to_owned(),
            _ => backend,
        };
        out.insert("agent".into(), name.into());
    }
    for (key, value) in [("model", &a.model), ("effort", &a.effort)] {
        if let Some(v) = set(value) {
            out.insert(key.into(), v.into());
        }
    }
    if let Some(Value::Object(mut p)) = prompt.and_then(|p| serde_json::to_value(p).ok()) {
        p.retain(|_, v| v.as_str().is_some_and(|v| !v.is_empty()));
        if let Some(Value::String(c)) = p.get_mut("command") {
            *c = format!("/{}", c.trim_start_matches('/'));
        }
        if let Some(Value::String(b)) = p.get_mut("builtin")
            && b == "reviewer"
        {
            *b = "review".into();
        }
        if !p.is_empty() {
            out.insert("prompt".into(), p.into());
        }
    }
    out.into()
}

fn copy_block(ui: &mut Ui, t: &ThemeTokens, role: &RecipeRole, id: Id) {
    ui.add_space(6.);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        if Button::new(tr(NS, "copy.label"))
            .small()
            .show(ui, t)
            .clicked()
        {
            ui.ctx().copy_text(review_json(role));
            ui.data_mut(|d| d.insert_temp(id, true));
        }
        label(ui, text(tr(NS, "copy.hint"), Type::Caption, t.c.text_muted));
    });
    if ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) {
        para(ui, tr(NS, "copy.done"), Type::Caption, t.c.text_muted);
    }
}

/// Set to open a task's loop dialog from elsewhere in its drawer.
pub(super) fn open_override(task_id: &str) -> Id {
    Id::unique(("task-loop-open", task_id))
}

/// The drawer's "Change the loop for this task" and its dialog.
pub(super) fn task_override(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    factory_id: &str,
    task_id: &str,
    in_force: Option<&ReviewLoop>,
    overridden: bool,
) {
    const NS: &str = "factoryDetail";
    let id = Id::unique(("task-loop", task_id));
    let mut draft: Option<ReviewLoop> = ui.data(|x| x.get_temp(id));
    // Asked for by the loop question's "Change the loop".
    if ui
        .data_mut(|x| x.remove_temp::<bool>(open_override(task_id)))
        .is_some()
    {
        draft = Some(in_force.cloned().unwrap_or_default());
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        if overridden {
            chip(ui, t, tr(NS, "loop.overridden"));
        }
        if Button::new(tr(NS, "loop.change_for_task"))
            .small()
            .show(ui, t)
            .clicked()
        {
            draft = Some(in_force.cloned().unwrap_or_default());
        }
    });
    if let Some(mut l) = draft.take() {
        let mut send: Option<Option<ReviewLoop>> = None;
        let mut close = false;
        let height = (ui.ctx().content_rect().height() - 200.).max(160.);
        let modal = crate::ui::modal::new(id.with("modal"))
            .backdrop_color(t.c.overlay_bg_heavy)
            .frame(
                egui::Frame::NONE
                    .fill(t.c.app_bg)
                    .stroke(egui::Stroke::new(1., t.c.sidebar_border))
                    .corner_radius(radius(t.radii.xl))
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width(420.);
                ui.spacing_mut().item_spacing = vec2(8., 4.);
                label(
                    ui,
                    text(tr(NS, "loop.modal_title"), Type::Title, t.c.text_primary),
                );
                let intro = if overridden {
                    "loop.modal_overridden"
                } else {
                    "loop.modal_intro"
                };
                para(ui, tr(NS, intro), Type::Caption, t.c.text_muted);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| editor(ui, t, &mut l));
                ui.horizontal(|ui| {
                    if overridden
                        && Button::ghost(tr(NS, "loop.use_recipe"))
                            .show(ui, t)
                            .clicked()
                    {
                        send = Some(None);
                    }
                    if Button::ghost(tr("factory", "common.cancel"))
                        .show(ui, t)
                        .clicked()
                    {
                        close = true;
                    }
                    if Button::primary(tr(NS, "loop.save")).show(ui, t).clicked() {
                        send = Some(Some(l.clone()));
                    }
                });
            });
        if let Some(review_loop) = send {
            act(
                s,
                FactoryAction::Run(FactoryCmd::SetTaskReviewLoop {
                    factory_id: factory_id.to_owned(),
                    task_id: task_id.to_owned(),
                    review_loop: review_loop.map(Box::new),
                }),
            );
        } else if !close && !modal.should_close() {
            draft = Some(l);
        }
    }
    ui.data_mut(|x| {
        x.remove::<ReviewLoop>(id);
        if let Some(l) = draft {
            x.insert_temp(id, l);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_folded_into_the_described_loop() {
        let answers = [
            ("auto_rounds".to_string(), "3".to_string()),
            ("then".into(), "stop".into()),
            ("rereview".into(), "full".into()),
            ("blocking".into(), "P0,P1,P2,P3".into()),
        ];
        let l = answered(ReviewLoop::default(), &answers);
        assert_eq!(
            (l.auto_rounds, l.then, l.rereview),
            (3, LoopThen::Stop, Rereview::Full)
        );
        assert_eq!(blocking_choice(&l.blocking), 1);
    }

    #[test]
    fn a_described_sentence_lands_on_the_recipes_review_role() {
        let mut recipe = claudette::factory::recipe::default_recipe();
        let r = review_loop::describe_and_normalize(
            "Use Codex and Claude to review. Loop 3 times without asking, then ask me.",
            &Default::default(),
            &Unchecked,
        );
        review_loop::apply_patch(&mut recipe, &r.patch.expect("a patch"));
        let role = recipe
            .roles
            .iter()
            .find(|x| x.kind == RoleKind::Review)
            .unwrap();
        assert_eq!(role.agents.len(), 2);
        assert_eq!(role.review_loop.as_ref().unwrap().auto_rounds, 3);
        let json: Value = serde_json::from_str(&review_json(role)).unwrap();
        let review = &json["factory"]["review"];
        assert_eq!(review["loop"]["auto_rounds"], 3);
        assert_eq!(review["loop"]["then"], "ask_each_round");
        assert_eq!(review["reviewers"].as_array().unwrap().len(), 2);
    }

    fn drawn(recipe: &mut Recipe) -> String {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let theme = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            recipe_section(ui, &theme, recipe, "test");
        });
        out.textures_delta.clear();
        fn walk(shape: &egui::Shape, into: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    into.push_str(t.galley.text());
                    into.push('\n');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                _ => {}
            }
        }
        let mut found = String::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut found));
        found
    }

    #[test]
    fn the_loop_controls_show_their_hints_off_and_keep_a_custom_list() {
        let mut recipe = claudette::factory::recipe::default_recipe();
        let i = recipe
            .roles
            .iter()
            .position(|r| r.kind == RoleKind::Review)
            .unwrap();
        recipe.roles[i].review_loop = None;
        let off = drawn(&mut recipe);
        assert!(off.contains(tr(NS, "fix.hint")), "{off}");
        assert!(off.contains(tr(NS, "scope.hint")));
        assert!(recipe.roles[i].review_loop.is_none());

        recipe.roles[i].review_loop = Some(ReviewLoop {
            blocking: vec![FindingPriority::P0],
            fix: FixMode::parse("swarm"),
            ..Default::default()
        });
        let on = drawn(&mut recipe);
        assert!(on.lines().any(|l| l == "P0"), "{on}");
        assert!(on.contains("swarm"), "{on}");
        let kept = recipe.roles[i].review_loop.as_ref().unwrap();
        assert_eq!(kept.blocking, [FindingPriority::P0]);
    }
}
