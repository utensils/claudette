use std::collections::BTreeSet;

use super::*;
use crate::factory::recipe::{default_recipe, render_member_prompt, resolve_role, validate_recipe};
use crate::factory::templates;
use crate::model::factory_review_loop::FindingOutcome;
use crate::model::{RecipeMerge, RecipeRole};

const BOARD_SENTENCE: &str = "After implementation use the codex + antigravity to perform a \
review of Claude's work. Use Claude and the /security-review command. Incorporate findings from \
all 3 agents and run them again. Loop them 3 times without asking, after 3 ask me if I want to \
continue to iterate.";

const BOARD_JSON: &str =
    include_str!("../../ui/src/components/factory/recipe/claudetteJsonReview.fixture.json");

fn input(json: serde_json::Value) -> ReviewInput {
    serde_json::from_value(json).unwrap()
}

fn errors(json: serde_json::Value) -> Vec<RecipeIssue> {
    normalize(&input(json)).unwrap_err()
}

fn reviewer_brief() -> PromptSource {
    PromptSource {
        builtin: Some("reviewer".into()),
        ..PromptSource::default()
    }
}

fn command(name: &str) -> PromptSource {
    PromptSource {
        command: Some(name.into()),
        ..PromptSource::default()
    }
}

fn agent(backend: &str, prompt: Option<PromptSource>) -> RecipeAgent {
    RecipeAgent {
        backend_id: Some(backend.into()),
        prompt,
        ..RecipeAgent::default()
    }
}

fn review_role(recipe: &Recipe) -> &RecipeRole {
    recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Review)
        .unwrap()
}

/// The role with what the input itself chooses blanked: models (the
/// sentence names none) and the owner's words (only the sentence has them).
fn comparable(role: &RecipeRole) -> RecipeRole {
    let mut role = role.clone();
    for a in &mut role.agents {
        a.model = None;
    }
    if let Some(m) = &mut role.merge {
        m.agent.model = None;
    }
    if let Some(l) = &mut role.review_loop {
        l.described_as = None;
    }
    role
}

fn patched(patch: &ReviewPatch) -> Recipe {
    let mut recipe = default_recipe();
    apply_patch(&mut recipe, patch);
    recipe
}

// --- the three ways in agree (acceptance) ---

#[test]
fn sentence_board_json_and_editor_payload_yield_the_same_review_role() {
    // 1. "Describe it".
    let described = describe(BOARD_SENTENCE, &DescribeCatalog::default());
    assert_eq!(described.issues, vec![], "{described:#?}");
    let from_sentence = patched(&normalize(&described.review).unwrap().patch);

    // 2. The board's `.claudette.json`, read the way a repository's is.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".claudette.json"), BOARD_JSON).unwrap();
    let config = crate::config::load_config(dir.path()).unwrap().unwrap();
    assert_eq!(config.warnings, Vec::<String>::new());
    assert!(config.factory.as_ref().unwrap().recipe.is_none());
    let from_file = recipe::recipe_for_new_factory(Some(&config), &[]);

    // 3. The structured editor's payload.
    let editor = input(serde_json::json!({
        "reviewers": [
            {"agent": "codex", "model": "gpt-6-sol", "prompt": {"builtin": "reviewer"}},
            {"agent": "antigravity", "model": "gemini-4-neon", "prompt": {"builtin": "reviewer"}},
            {"agent": "anthropic", "model": "opus", "prompt": {"command": "security-review"}}
        ],
        "merge": {"agent": "anthropic", "model": "opus"},
        "loop": {
            "auto_rounds": 3, "then": "ask", "blocking": ["P0", "P1"], "rereview": "delta",
            "stop_early": ["fix_outgrows_change", "findings_on_fix_code", "preexisting_p0"],
            "fix": "same_session"
        }
    }));
    let from_editor = patched(&normalize(&editor).unwrap().patch);

    let expected = RecipeRole {
        agents: vec![
            agent("codex", Some(reviewer_brief())),
            agent("antigravity", Some(reviewer_brief())),
            agent("anthropic", Some(command("security-review"))),
        ],
        merge: Some(RecipeMerge {
            agent: agent("anthropic", None),
            ..review_role(&default_recipe()).merge.clone().unwrap()
        }),
        review_loop: Some(ReviewLoop {
            auto_rounds: 3,
            then: LoopThen::Ask,
            blocking: vec![FindingPriority::P0, FindingPriority::P1],
            rereview: Rereview::Delta,
            stop_early: all_stop_rules(),
            fix: FixMode::SameSession,
            applies_to: LoopScope::EveryTask,
            described_as: None,
        }),
        ..review_role(&default_recipe()).clone()
    };
    for (name, recipe) in [
        ("sentence", &from_sentence),
        ("file", &from_file),
        ("editor", &from_editor),
    ] {
        assert_eq!(comparable(review_role(recipe)), expected, "{name}");
        assert_eq!(validate_recipe(recipe), vec![], "{name}");
    }
    // The models are the input's own; the sentence names none.
    assert_eq!(
        review_role(&from_file).agents[0].model.as_deref(),
        Some("gpt-6-sol")
    );
    assert!(
        review_role(&from_sentence)
            .agents
            .iter()
            .all(|a| a.model.is_none())
    );
    // The owner's words are kept beside the result.
    assert_eq!(
        review_role(&from_sentence)
            .review_loop
            .as_ref()
            .unwrap()
            .described_as
            .as_deref(),
        Some(BOARD_SENTENCE)
    );
    // The built-in template is the same loop.
    let template = &templates::builtin_templates()[0];
    assert_eq!(template.name, templates::THREE_REVIEWER_LOOP);
    assert_eq!(comparable(review_role(&template.recipe)), expected);
    assert_eq!(validate_recipe(&template.recipe), vec![]);
}

#[test]
fn the_board_sentence_reads_as_the_board_shows() {
    let d = describe(BOARD_SENTENCE, &DescribeCatalog::default());
    let topics = |lines: &[DescribeLine]| lines.iter().map(|l| l.topic.clone()).collect::<Vec<_>>();
    assert_eq!(
        topics(&d.understood),
        ["reviewers", "merge", "fix", "auto_rounds", "then"]
    );
    assert!(
        d.understood[0].text.contains("/security-review"),
        "{:?}",
        d.understood[0]
    );
    assert!(
        d.understood[3]
            .text
            .contains("up to 3 rounds without asking")
    );
    let fields: Vec<_> = d.open_questions.iter().map(|q| q.field.as_str()).collect();
    assert_eq!(fields, ["rereview", "blocking"]);
    assert_eq!(d.open_questions[0].default, "delta");
    assert_eq!(d.open_questions[1].default, "P0,P1");
    assert_eq!(topics(&d.added), ["stop_early"]);
}

// --- "Describe it": further sentences ---

fn read(text: &str) -> Described {
    describe(text, &DescribeCatalog::default())
}

fn loop_of(d: &Described) -> ReviewLoop {
    normalize(&d.review)
        .unwrap()
        .patch
        .review_loop
        .expect("a loop")
}

fn backends(d: &Described) -> Vec<String> {
    d.review
        .reviewers
        .iter()
        .map(|r| r.agent.clone().unwrap())
        .collect()
}

#[test]
fn describe_reads_other_counts_and_endings() {
    let cases: &[(&str, &[&str], u32, LoopThen)] = &[
        (
            "Have Codex review it, two rounds, then ask me.",
            &["codex"],
            2,
            LoopThen::Ask,
        ),
        (
            "Codex and Claude Code review. Stop after 2.",
            &["codex", "anthropic"],
            2,
            LoopThen::Stop,
        ),
        (
            "Use antigravity to review up to 4 times, then accept and move on.",
            &["antigravity"],
            4,
            LoopThen::Continue,
        ),
        (
            "Review with Claude once and stop and ask me.",
            &["anthropic"],
            1,
            LoopThen::Stop,
        ),
    ];
    for (text, want, rounds, then) in cases {
        let d = read(text);
        assert_eq!(d.issues, vec![], "{text}");
        assert_eq!(backends(&d), *want, "{text}");
        let l = loop_of(&d);
        assert_eq!(l.auto_rounds, *rounds, "{text}");
        assert_eq!(l.then, *then, "{text}");
        assert!(
            !d.open_questions
                .iter()
                .any(|q| q.field == "auto_rounds" || q.field == "then"),
            "{text}: {:?}",
            d.open_questions
        );
    }
}

#[test]
fn describe_asks_about_a_missing_count_with_the_default_preselected() {
    let d = read("Codex reviews every change with the /review-pr command, then ask me.");
    let q = d
        .open_questions
        .iter()
        .find(|q| q.field == "auto_rounds")
        .expect("a question about rounds");
    assert_eq!(q.default, "1");
    assert_eq!(loop_of(&d).auto_rounds, 1);
    assert_eq!(
        d.review.reviewers[0]
            .prompt
            .as_ref()
            .unwrap()
            .command
            .as_deref(),
        Some("review-pr")
    );
}

#[test]
fn describe_reports_an_unknown_agent_name() {
    let d = read("Use gpt9 and codex to review it 3 times.");
    assert_eq!(
        d.issues,
        vec![RecipeIssue::UnknownAgentName {
            name: "gpt9".into()
        }]
    );
    assert_eq!(backends(&d), ["codex"]);
}

#[test]
fn describe_knows_catalog_labels_and_attaches_skills() {
    let catalog = DescribeCatalog {
        backends: vec![CatalogBackend {
            id: "ollama-local".into(),
            label: "Local Llama".into(),
        }],
    };
    let d = describe(
        "Use local llama with the pr-review skill and codex, 2 rounds, risky tasks only.",
        &catalog,
    );
    assert_eq!(d.issues, vec![]);
    assert_eq!(backends(&d), ["ollama-local", "codex"]);
    assert_eq!(
        d.review.reviewers[0]
            .prompt
            .as_ref()
            .unwrap()
            .skill
            .as_deref(),
        Some("pr-review")
    );
    assert_eq!(d.review.reviewers[1].prompt, Some(reviewer_brief()));
    let l = loop_of(&d);
    assert_eq!(l.applies_to, LoopScope::RiskyOnly);
    assert_eq!(l.auto_rounds, 2);
}

#[test]
fn describe_reads_rereview_and_blocking_when_said() {
    let d =
        read("Codex reviews 3 times; later rounds review the whole branch, any finding counts.");
    let l = loop_of(&d);
    assert_eq!(l.rereview, Rereview::Full);
    assert_eq!(l.blocking.len(), 4);
    assert!(
        d.open_questions
            .iter()
            .all(|q| q.field != "rereview" && q.field != "blocking")
    );
    let d = read("Codex reviews 3 times, only P0 findings need a round.");
    assert_eq!(loop_of(&d).blocking, [FindingPriority::P0]);
}

#[test]
fn describe_of_nothing_recognisable_is_empty_with_a_helpful_issue() {
    for text in ["", "Make it nice.", "Please be careful with the database."] {
        let d = read(text);
        assert_eq!(d.review, ReviewInput::default(), "{text}");
        assert_eq!(d.issues, vec![RecipeIssue::NothingUnderstood], "{text}");
        assert!(d.understood.is_empty() && d.added.is_empty() && d.open_questions.is_empty());
        let result = describe_and_normalize(text, &DescribeCatalog::default(), &no_skills());
        assert_eq!(result.patch, None);
    }
}

#[test]
fn describe_and_normalize_returns_the_patch() {
    let skills: BTreeSet<String> = ["security-review".to_string()].into();
    let result = describe_and_normalize(BOARD_SENTENCE, &DescribeCatalog::default(), &skills);
    let patch = result.patch.unwrap();
    assert_eq!(patch.agents.len(), 3);
    assert_eq!(patch.review_loop.unwrap().auto_rounds, 3);
    let json = serde_json::to_value(describe_and_normalize(
        "Make it nice.",
        &DescribeCatalog::default(),
        &skills,
    ))
    .unwrap();
    assert_eq!(json["issues"][0]["issue"], "nothing_understood");
    assert!(json["patch"].is_null());
    // A reviewer's command the repository lacks: no patch, and an issue.
    let result = describe_and_normalize(BOARD_SENTENCE, &DescribeCatalog::default(), &no_skills());
    assert_eq!(result.patch, None);
    assert_eq!(
        result.described.issues,
        vec![RecipeIssue::UnknownReviewerCommand {
            role: "review".into(),
            reviewer: 2,
            name: "security-review".into()
        }]
    );
}

fn no_skills() -> BTreeSet<String> {
    BTreeSet::new()
}

// --- fix round: sentences that were read wrongly ---

#[test]
fn an_explicit_count_beats_once_and_once_as_a_conjunction_is_no_count() {
    let d = read("Once Codex has reviewed it, loop 3 times, then ask me.");
    assert_eq!(d.issues, vec![]);
    assert_eq!(backends(&d), ["codex"]);
    assert_eq!(loop_of(&d).auto_rounds, 3);
    assert_eq!(loop_of(&d).then, LoopThen::Ask);
    // Explicit wins over a later adverb too.
    assert_eq!(
        loop_of(&read("Codex reviews 3 times, twice is not enough, ask me.")).auto_rounds,
        3
    );
    // "once" opening a sentence with no other count leaves the count open.
    let d = read("Once Codex has reviewed it, ask me.");
    assert!(
        d.open_questions.iter().any(|q| q.field == "auto_rounds"),
        "{d:#?}"
    );
}

#[test]
fn negated_trigger_words_do_not_set_what_happens_after() {
    let d = read("Codex reviews 3 times. Don't stop, ask me after.");
    assert_eq!(loop_of(&d).then, LoopThen::Ask);
    for text in [
        "Codex reviews 3 times and does not stop.",
        "Codex reviews 3 times, never accept open findings.",
        "Codex reviews 3 times; do not ask me.",
    ] {
        let d = read(text);
        assert!(
            d.open_questions.iter().any(|q| q.field == "then"),
            "{text}: {:#?}",
            d.understood
        );
        assert!(!d.understood.iter().any(|l| l.topic == "then"), "{text}");
    }
}

#[test]
fn an_agent_that_fixes_is_not_a_reviewer() {
    for text in [
        "Codex reviews, Claude fixes.",
        "Codex reviews twice and Claude will fix the findings.",
        "Codex reviews the code Claude wrote, 2 rounds.",
    ] {
        let d = read(text);
        assert_eq!(backends(&d), ["codex"], "{text}");
        assert!(
            d.understood.iter().any(|l| l.topic == "fixer"),
            "{text}: {:#?}",
            d.understood
        );
        assert_eq!(d.review.merge, None, "{text}");
    }
}

#[test]
fn a_command_no_agent_runs_is_an_issue_not_dropped() {
    let d = read("Run /security-review and loop 2 times");
    assert_eq!(
        d.issues,
        vec![RecipeIssue::CommandWithoutAgent {
            name: "/security-review".into()
        }]
    );
    assert!(d.open_questions.iter().any(|q| q.field == "reviewers"));
    assert!(!d.understood.iter().any(|l| l.topic == "reviewers"));
    let result = describe_and_normalize(
        "Run /security-review and loop 2 times",
        &DescribeCatalog::default(),
        &no_skills(),
    );
    assert_eq!(result.patch, None);
}

#[test]
fn a_loop_with_no_named_reviewer_asks_who_reviews() {
    let d = read("Loop 3 times, then ask me.");
    assert_eq!(d.issues, vec![]);
    assert!(d.review.reviewers.is_empty());
    let q = d
        .open_questions
        .iter()
        .find(|q| q.field == "reviewers")
        .unwrap();
    assert_eq!(q.default, "keep");
    let result = describe_and_normalize(
        "Loop 3 times, then ask me.",
        &DescribeCatalog::default(),
        &no_skills(),
    );
    // The patch changes the loop only; the recipe's reviewers stay.
    assert!(result.patch.unwrap().agents.is_empty());
}

#[test]
fn no_loop_means_todays_single_round() {
    for text in ["Codex reviews, don't loop.", "Codex reviews once, no loop."] {
        let d = read(text);
        assert_eq!(d.review.review_loop, None, "{text}");
        assert!(d.understood.iter().any(|l| l.topic == "loop"), "{text}");
        assert!(
            !d.open_questions
                .iter()
                .any(|q| q.field == "auto_rounds" || q.field == "then"),
            "{text}"
        );
        assert!(d.added.iter().all(|l| l.topic != "stop_early"), "{text}");
        let n = normalize(&d.review).unwrap();
        assert_eq!(n.patch.review_loop, None);
        assert_eq!(n.patch.agents, vec![agent("codex", Some(reviewer_brief()))]);
    }
}

#[test]
fn no_more_than_and_at_most_are_counts() {
    let d = read("Codex reviews, no more than 2 rounds then stop.");
    assert_eq!(loop_of(&d).auto_rounds, 2);
    assert_eq!(loop_of(&d).then, LoopThen::Stop);
    assert_eq!(
        loop_of(&read("Codex reviews at most 4, then ask me.")).auto_rounds,
        4
    );
}

#[test]
fn ask_me_every_time_is_one_round_then_ask_said_as_understood() {
    // auto_rounds 0 is invalid (the first round always runs), so "every
    // time" is one round on its own and then an ask before each further one.
    let d = read("Codex reviews; ask me every time.");
    let l = loop_of(&d);
    assert_eq!((l.auto_rounds, l.then), (1, LoopThen::Ask));
    let then = d.understood.iter().find(|l| l.topic == "then").unwrap();
    assert!(
        then.text.contains("every round after the first"),
        "{then:?}"
    );
    assert!(!d.open_questions.iter().any(|q| q.field == "auto_rounds"));
}

#[test]
fn a_number_of_agents_is_not_a_round_count() {
    let d = read("Use 3 agents: codex, antigravity and claude. Ask me after.");
    assert!(
        d.open_questions.iter().any(|q| q.field == "auto_rounds"),
        "{d:#?}"
    );
    assert_eq!(backends(&d), ["codex", "antigravity", "anthropic"]);
}

#[test]
fn empty_and_non_english_text_is_not_guessed_at() {
    for text in [
        "",
        "   ",
        "Bitte zweimal sorgfältig prüfen.",
        "レビューを三回してください",
    ] {
        let d = read(text);
        assert_eq!(d.review, ReviewInput::default(), "{text}");
        assert_eq!(d.issues, vec![RecipeIssue::NothingUnderstood], "{text}");
    }
    // A known agent name in another language is read; the rest is asked.
    let d = read("Codex soll prüfen.");
    assert_eq!(backends(&d), ["codex"]);
    let fields: Vec<_> = d.open_questions.iter().map(|q| q.field.as_str()).collect();
    assert!(
        fields.contains(&"auto_rounds") && fields.contains(&"then"),
        "{fields:?}"
    );
}

// --- normalize: fields, aliases, issues ---

#[test]
fn normalize_reads_every_field_and_alias() {
    let n = normalize(&input(serde_json::json!({
        "reviewers": [
            {"agent": "Claude-Code", "model": " opus ", "effort": "high", "prompt": {"builtin": "review-brief"}},
            {"backend": "claude", "prompt": {"skill": "/pr-review", "append": "Be brief."}},
            {"backend_id": "codex_native"}
        ],
        "merge": {"agent": "codex", "prompt": {"builtin": "merge-reviews"}},
        "fix": "fresh",
        "loop": {
            "auto_rounds": 10, "then": "stop_and_ask", "blocking": ["p2", "P0", "P0"],
            "rereview": "full", "stop_early": ["preexisting_p0"], "applies_to": "risky_only",
            "described_as": " my words "
        }
    })))
    .unwrap();
    assert_eq!(n.warnings, vec![]);
    let p = n.patch;
    assert_eq!(
        p.agents[0],
        RecipeAgent {
            backend_id: Some("anthropic".into()),
            model: Some("opus".into()),
            effort: Some("high".into()),
            prompt: Some(reviewer_brief()),
        }
    );
    assert_eq!(p.agents[1].backend_id.as_deref(), Some("anthropic"));
    assert_eq!(
        p.agents[1].prompt,
        Some(PromptSource {
            skill: Some("pr-review".into()),
            append: Some("Be brief.".into()),
            ..PromptSource::default()
        })
    );
    assert_eq!(p.agents[2], agent("codex_native", None));
    assert_eq!(p.merge_agent, Some(agent("codex", None)));
    assert_eq!(
        p.merge_prompt.unwrap().builtin.as_deref(),
        Some("merge-reviews")
    );
    assert_eq!(
        p.review_loop,
        Some(ReviewLoop {
            auto_rounds: 10,
            then: LoopThen::Stop,
            blocking: vec![FindingPriority::P0, FindingPriority::P2],
            rereview: Rereview::Full,
            stop_early: vec![StopRule::PreexistingP0],
            fix: FixMode::Fresh,
            applies_to: LoopScope::RiskyOnly,
            described_as: Some("my words".into()),
        })
    );
    // `accept` and `ask_each_round` are the board's other spellings.
    for (then, want) in [
        ("accept", LoopThen::Continue),
        ("ask_each_round", LoopThen::Ask),
    ] {
        let n = normalize(&input(serde_json::json!({"loop": {"then": then}}))).unwrap();
        assert_eq!(n.patch.review_loop.unwrap().then, want);
    }
    // No loop and no fix: no loop.
    let n = normalize(&input(
        serde_json::json!({"reviewers": [{"agent": "codex"}]}),
    ))
    .unwrap();
    assert_eq!(n.patch.review_loop, None);
}

#[test]
fn unknown_keys_are_warnings_and_the_rest_still_applies() {
    let n = normalize(&input(serde_json::json!({
        "reviewer": [],
        "reviewers": [{"agnet": "codex", "agent": "antigravity"}],
        "merge": {"agent": "anthropic", "modle": "opus"},
        "loop": {"auto_round": 3}
    })))
    .unwrap();
    let key = |path: &str, key: &str| RecipeIssue::UnknownKey {
        path: path.into(),
        key: key.into(),
    };
    assert_eq!(
        n.warnings,
        vec![
            key("review", "reviewer"),
            key("review.reviewers[0]", "agnet"),
            key("review.merge", "modle"),
            key("review.loop", "auto_round"),
        ]
    );
    assert!(n.warnings.iter().all(RecipeIssue::is_warning));
    assert_eq!(n.patch.agents, vec![agent("antigravity", None)]);
    assert_eq!(n.patch.review_loop.unwrap().auto_rounds, 1);
}

#[test]
fn each_loop_error_is_reported() {
    let role = || SHORTHAND_ROLE.to_string();
    for (n, value) in [(0, 0), (11, 11), (-1, -1)] {
        assert!(
            errors(serde_json::json!({"loop": {"auto_rounds": n}})).contains(
                &RecipeIssue::AutoRoundsOutOfRange {
                    role: role(),
                    value
                }
            ),
            "{n}"
        );
    }
    assert!(normalize(&input(serde_json::json!({"loop": {"auto_rounds": 1}}))).is_ok());
    assert!(normalize(&input(serde_json::json!({"loop": {"auto_rounds": 10}}))).is_ok());

    assert_eq!(
        errors(serde_json::json!({"loop": {"blocking": []}})),
        vec![RecipeIssue::EmptyBlocking { role: role() }]
    );
    let unknown = |field: &str, value: &str| RecipeIssue::UnknownLoopValue {
        role: role(),
        field: field.into(),
        value: value.into(),
    };
    assert_eq!(
        errors(serde_json::json!({"loop": {"blocking": ["P5", "P1"]}})),
        vec![unknown("blocking", "P5")]
    );
    for (field, value) in [
        ("then", "sometimes"),
        ("rereview", "partial"),
        ("fix", "teleport"),
        ("applies_to", "fridays"),
    ] {
        assert_eq!(
            errors(serde_json::json!({"loop": {field: value}})),
            vec![unknown(field, value)],
            "{field}"
        );
    }
    assert_eq!(
        errors(serde_json::json!({"loop": {"stop_early": ["preexisting_p0", "too_slow"]}})),
        vec![unknown("stop_early", "too_slow")]
    );
    // An unknown value is reported, never silently replaced by the default.
    assert_eq!(
        errors(serde_json::json!({"fix": "teleport", "loop": {}})),
        vec![unknown("fix", "teleport")]
    );
}

#[test]
fn reviewer_and_merge_prompts_get_the_builtin_check() {
    let issues = errors(serde_json::json!({
        "reviewers": [{"agent": "codex"}, {"agent": "codex", "prompt": {"builtin": "nope"}}],
        "merge": {"agent": "anthropic", "prompt": {"builtin": "merge-nope"}}
    }));
    assert_eq!(
        issues,
        vec![
            RecipeIssue::UnknownReviewerBuiltin {
                role: SHORTHAND_ROLE.into(),
                reviewer: 1,
                name: "nope".into()
            },
            RecipeIssue::UnknownBuiltin {
                role: SHORTHAND_ROLE.into(),
                name: "merge-nope".into()
            },
        ]
    );
    // Errors come back together with the warnings.
    let issues = errors(serde_json::json!({"extra": 1, "loop": {"auto_rounds": 0}}));
    assert_eq!(issues.len(), 2);
    assert!(issues[0].is_warning() && !issues[1].is_warning());
}

// --- validate_recipe hooks ---

fn with_review(edit: impl FnOnce(&mut RecipeRole)) -> Recipe {
    let mut recipe = default_recipe();
    let role = recipe
        .roles
        .iter_mut()
        .find(|r| r.kind == RoleKind::Review)
        .unwrap();
    edit(role);
    recipe
}

#[test]
fn validate_flags_a_loop_or_member_prompt_on_a_non_review_role() {
    let mut recipe = default_recipe();
    let fix = recipe.roles.iter_mut().find(|r| r.id == "fix").unwrap();
    fix.review_loop = Some(ReviewLoop::default());
    fix.agents[0].prompt = Some(reviewer_brief());
    assert_eq!(
        validate_recipe(&recipe),
        vec![
            RecipeIssue::ReviewLoopOnNonReviewRole { role: "fix".into() },
            RecipeIssue::ReviewerPromptOnNonReviewRole { role: "fix".into() },
        ]
    );
}

#[test]
fn validate_flags_a_prompt_on_a_fallback_or_the_merge_agent() {
    let recipe = with_review(|r| r.fallback = vec![agent("codex", Some(reviewer_brief()))]);
    assert_eq!(
        validate_recipe(&recipe),
        vec![RecipeIssue::PromptOnFallbackOrMergeAgent {
            role: "review".into()
        }]
    );
    let recipe = with_review(|r| r.merge.as_mut().unwrap().agent.prompt = Some(reviewer_brief()));
    assert_eq!(
        validate_recipe(&recipe),
        vec![RecipeIssue::PromptOnFallbackOrMergeAgent {
            role: "review".into()
        }]
    );
}

#[test]
fn validate_checks_a_typed_loop_like_the_shorthand() {
    let recipe = with_review(|r| {
        r.review_loop = Some(ReviewLoop {
            auto_rounds: 0,
            blocking: vec![],
            then: LoopThen::Unknown("later".into()),
            ..ReviewLoop::default()
        })
    });
    assert_eq!(
        validate_recipe(&recipe),
        vec![
            RecipeIssue::AutoRoundsOutOfRange {
                role: "review".into(),
                value: 0
            },
            RecipeIssue::EmptyBlocking {
                role: "review".into()
            },
            RecipeIssue::UnknownLoopValue {
                role: "review".into(),
                field: "then".into(),
                value: "later".into()
            },
        ]
    );
    let recipe = with_review(|r| r.review_loop = Some(ReviewLoop::default()));
    assert_eq!(validate_recipe(&recipe), vec![]);
}

#[test]
fn reviewer_skills_and_commands_are_checked_against_the_lookup() {
    let recipe = with_review(|r| {
        r.agents = vec![
            agent("codex", Some(command("/security-review"))),
            agent(
                "codex",
                Some(PromptSource {
                    skill: Some("gone".into()),
                    ..PromptSource::default()
                }),
            ),
            agent("codex", Some(command("also-gone"))),
            agent("codex", None),
        ]
    });
    let skills: BTreeSet<String> = ["security-review".to_string()].into();
    assert_eq!(
        check_reviewer_prompts(&recipe, &skills),
        vec![
            RecipeIssue::UnknownReviewerSkill {
                role: "review".into(),
                reviewer: 1,
                name: "gone".into()
            },
            RecipeIssue::UnknownReviewerCommand {
                role: "review".into(),
                reviewer: 2,
                name: "also-gone".into()
            },
        ]
    );
    // The editor's prompt check names them too.
    let problems = templates::check_prompts(&recipe, &skills);
    assert_eq!(problems.len(), 2);
    assert!(
        problems
            .iter()
            .all(|p| p.field == templates::PromptField::Reviewer)
    );
}

// --- per-reviewer prompt rendering (acceptance) ---

#[test]
fn three_reviewers_get_three_first_messages_each_with_the_report_instructions() {
    let recipe = with_review(|r| {
        r.agents = vec![
            agent("codex", Some(reviewer_brief())),
            agent(
                "antigravity",
                Some(PromptSource {
                    inline: Some("Look hard at {{task_title}}.".into()),
                    ..PromptSource::default()
                }),
            ),
            agent("anthropic", Some(command("/security-review"))),
        ];
    });
    let role = resolve_role(&recipe, "review").unwrap();
    let vars = PromptVars {
        task_title: "Add refunds".into(),
        ..PromptVars::default()
    };
    let skills: BTreeSet<String> = ["security-review".to_string()].into();
    let texts: Vec<String> = (0..3)
        .map(|i| render_member_prompt(&role, i, &vars, &skills).unwrap().text)
        .collect();
    // The review brief, exactly as the role's own prompt renders it.
    assert_eq!(
        texts[0],
        recipe::render_prompt(&role, &vars, &skills).unwrap().text
    );
    assert!(texts[1].starts_with("Look hard at Add refunds."));
    // The command is the whole first line; the rest follows a blank line.
    assert!(texts[2].starts_with("/security-review\n\n"), "{}", texts[2]);
    assert_ne!(texts[0], texts[1]);
    assert_ne!(texts[1], texts[2]);
    let report = crate::factory::briefs::REVIEWER_REPORT_INSTRUCTIONS.trim_end();
    for text in &texts {
        assert!(text.contains("report_submit"), "{text}");
        let context = text.find("\n<task_context>\n").expect("context block");
        assert!(text.contains("<task>Add refunds</task>"));
        // The context block closes the prompt, after the instructions.
        if let Some(at) = text.find(report) {
            assert!(at < context);
        }
    }
    // An inline or command prompt has no report instructions of its own,
    // so the block is appended in full.
    for text in &texts[1..] {
        assert!(text.contains(report), "{text}");
    }
}

#[test]
fn a_member_without_its_own_prompt_or_with_only_an_append_uses_the_roles() {
    let recipe = with_review(|r| {
        r.prompt = command("review-pr");
        r.agents = vec![
            agent("codex", None),
            agent(
                "codex",
                Some(PromptSource {
                    append: Some("Focus on SQL.".into()),
                    ..PromptSource::default()
                }),
            ),
        ];
    });
    let role = resolve_role(&recipe, "review").unwrap();
    assert_eq!(member_prompt_of(&role, 0), command("review-pr"));
    assert_eq!(
        member_prompt_of(&role, 1),
        PromptSource {
            command: Some("review-pr".into()),
            append: Some("Focus on SQL.".into()),
            ..PromptSource::default()
        }
    );
    // A fallback renders with the failed member's index; past the end is
    // the role's prompt.
    assert_eq!(member_prompt_of(&role, 7), command("review-pr"));
    // A role without member prompts renders exactly as before.
    let plain = resolve_role(&default_recipe(), "review").unwrap();
    let skills = BTreeSet::new();
    assert_eq!(
        render_member_prompt(&plain, 0, &PromptVars::default(), &skills).unwrap(),
        recipe::render_prompt(&plain, &PromptVars::default(), &skills).unwrap()
    );
}

fn member_prompt_of(role: &recipe::ResolvedRole, i: usize) -> PromptSource {
    recipe::member_prompt(role, i)
}

// --- growth stops (acceptance) ---

fn numbers(original: u64, fix: u64, blocking: u32, on_fix: u32, p0: u32) -> GrowthNumbers {
    GrowthNumbers {
        original_lines: original,
        fix_lines: fix,
        blocking,
        blocking_on_fix_code: on_fix,
        preexisting_p0: p0,
    }
}

#[test]
fn fix_outgrows_change_trips_only_when_strictly_greater() {
    let l = ReviewLoop::default();
    assert_eq!(growth_stops(&l, 2, &numbers(100, 100, 0, 0, 0)), vec![]);
    assert_eq!(
        growth_stops(&l, 2, &numbers(100, 101, 0, 0, 0)),
        vec![StopRule::FixOutgrowsChange]
    );
}

#[test]
fn findings_on_fix_code_trips_only_above_half() {
    let l = ReviewLoop::default();
    assert_eq!(growth_stops(&l, 2, &numbers(100, 0, 4, 2, 0)), vec![]);
    assert_eq!(
        growth_stops(&l, 2, &numbers(100, 0, 4, 3, 0)),
        vec![StopRule::FindingsOnFixCode]
    );
    assert_eq!(
        growth_stops(&l, 2, &numbers(100, 0, 1, 1, 0)),
        vec![StopRule::FindingsOnFixCode]
    );
    // No blocking findings: nothing to be more than half of.
    assert_eq!(growth_stops(&l, 2, &numbers(100, 0, 0, 0, 0)), vec![]);
    // Large counts do not overflow.
    assert_eq!(
        growth_stops(&l, 2, &numbers(0, 0, u32::MAX, u32::MAX, 0)),
        vec![StopRule::FindingsOnFixCode]
    );
}

#[test]
fn preexisting_p0_trips_at_one_in_any_round() {
    let l = ReviewLoop::default();
    assert_eq!(growth_stops(&l, 1, &numbers(1, 0, 0, 0, 0)), vec![]);
    assert_eq!(
        growth_stops(&l, 1, &numbers(1, 0, 0, 0, 1)),
        vec![StopRule::PreexistingP0]
    );
}

#[test]
fn round_one_never_trips_the_growth_rules() {
    let l = ReviewLoop::default();
    assert_eq!(growth_stops(&l, 1, &numbers(1, 999, 4, 4, 0)), vec![]);
    assert_eq!(growth_stops(&l, 0, &numbers(1, 999, 4, 4, 0)), vec![]);
    assert_eq!(
        growth_stops(&l, 2, &numbers(1, 999, 4, 4, 1)),
        all_stop_rules()
    );
}

#[test]
fn disabled_rules_never_trip() {
    let all = numbers(1, 999, 4, 4, 9);
    let none = ReviewLoop {
        stop_early: vec![],
        ..ReviewLoop::default()
    };
    assert_eq!(growth_stops(&none, 5, &all), vec![]);
    for rule in all_stop_rules() {
        let only = ReviewLoop {
            stop_early: vec![rule.clone()],
            ..ReviewLoop::default()
        };
        assert_eq!(growth_stops(&only, 5, &all), vec![rule]);
    }
}

// --- next_step (acceptance) ---

/// Name, loop, round just finished, open blocking, stops, rounds granted, step.
type StepRow = (
    &'static str,
    ReviewLoop,
    u32,
    u32,
    Vec<StopRule>,
    u32,
    LoopStep,
);

#[test]
fn next_step_table() {
    let ask = ReviewLoop {
        auto_rounds: 3,
        ..ReviewLoop::default()
    };
    let with = |then: LoopThen| ReviewLoop {
        then,
        ..ask.clone()
    };
    let cap = |rounds| LoopReason::RoundCap { rounds };
    let growth = vec![StopRule::FixOutgrowsChange];
    let rows: Vec<StepRow> = vec![
        (
            "no blocking converges",
            ask.clone(),
            1,
            0,
            vec![],
            0,
            LoopStep::Converged,
        ),
        (
            "no blocking beats a stop",
            ask.clone(),
            2,
            0,
            growth.clone(),
            0,
            LoopStep::Converged,
        ),
        (
            "under the cap fixes",
            ask.clone(),
            1,
            2,
            vec![],
            0,
            LoopStep::FixThenReview,
        ),
        (
            "last auto round fixes",
            ask.clone(),
            2,
            1,
            vec![],
            0,
            LoopStep::FixThenReview,
        ),
        (
            "a growth stop asks",
            ask.clone(),
            2,
            1,
            growth.clone(),
            0,
            LoopStep::AskOwner {
                reason: LoopReason::Growth {
                    rules: growth.clone(),
                },
            },
        ),
        (
            "at the cap asks",
            ask.clone(),
            3,
            1,
            vec![],
            0,
            LoopStep::AskOwner { reason: cap(3) },
        ),
        (
            "one yes buys one round",
            ask.clone(),
            3,
            1,
            vec![],
            1,
            LoopStep::FixThenReview,
        ),
        (
            "and only one",
            ask.clone(),
            4,
            1,
            vec![],
            1,
            LoopStep::AskOwner { reason: cap(4) },
        ),
        (
            "stop at the cap",
            with(LoopThen::Stop),
            3,
            1,
            vec![],
            0,
            LoopStep::Stop { reason: cap(3) },
        ),
        (
            "continue at the cap",
            with(LoopThen::Continue),
            3,
            1,
            vec![],
            0,
            LoopStep::AcceptOpen,
        ),
        (
            "unknown then asks",
            with(LoopThen::Unknown("x".into())),
            3,
            1,
            vec![],
            0,
            LoopStep::AskOwner { reason: cap(3) },
        ),
        (
            "default loop: one round then ask",
            ReviewLoop::default(),
            1,
            1,
            vec![],
            0,
            LoopStep::AskOwner { reason: cap(1) },
        ),
    ];
    for (name, l, round, open, stops, granted, want) in rows {
        assert_eq!(next_step(&l, round, open, &stops, granted), want, "{name}");
    }
}

#[test]
fn open_blocking_counts_listed_priorities_and_unprioritised_findings() {
    let f = |p: Option<FindingPriority>| BlockingFinding {
        priority: p,
        ..BlockingFinding::default()
    };
    let findings = [
        f(Some(FindingPriority::P0)),
        f(Some(FindingPriority::P1)),
        f(Some(FindingPriority::P2)),
        f(None),
    ];
    assert_eq!(count_open_blocking(&ReviewLoop::default(), &findings), 3);
    let only_p0 = ReviewLoop {
        blocking: vec![FindingPriority::P0],
        ..ReviewLoop::default()
    };
    assert_eq!(count_open_blocking(&only_p0, &findings), 2);
}

// --- carry_forward ---

fn finding(id: &str, path: &str, line: i64, by: &str) -> LedgerFinding {
    LedgerFinding {
        id: id.into(),
        round_raised: 1,
        priority: Some(FindingPriority::P1),
        category: Some("correctness".into()),
        path: path.into(),
        line: Some(line),
        scenario: format!("{id} scenario"),
        raised_by: vec![by.into()],
        ..LedgerFinding::default()
    }
}

#[test]
fn carry_forward_matches_by_id_or_location_and_keeps_history() {
    let mut first = finding("a", "src/x.rs", 10, "codex");
    first.outcome = FindingOutcome::Fixed;
    first.dissent = vec![crate::model::factory_review_loop::FindingDissent {
        reviewer: "antigravity".into(),
        priority: Some(FindingPriority::P2),
        ..Default::default()
    }];
    let prev = vec![first, finding("b", "src/y.rs", 5, "claude")];

    let mut same_id = finding("a", "src/elsewhere.rs", 99, "claude");
    same_id.round_raised = 2;
    let mut same_place = finding("new-id", "src/y.rs", 5, "codex");
    same_place.round_raised = 2;
    let mut fresh = finding("c", "src/y.rs", 6, "codex");
    fresh.round_raised = 2;

    let ledger = carry_forward(&prev, vec![same_id, same_place, fresh]);
    assert_eq!(
        ledger.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
    assert_eq!(ledger[0].outcome, FindingOutcome::Carried);
    assert_eq!(ledger[0].round_raised, 1);
    assert_eq!(ledger[0].path, "src/x.rs");
    assert_eq!(ledger[0].raised_by, ["codex", "claude"]);
    assert_eq!(ledger[0].dissent.len(), 1);
    assert_eq!(ledger[1].outcome, FindingOutcome::Carried);
    assert_eq!(ledger[1].raised_by, ["claude", "codex"]);
    assert_eq!(ledger[2].outcome, FindingOutcome::Open);
    assert_eq!(ledger[2].round_raised, 2);
    // A different category at the same place is a different finding.
    let mut other = finding("d", "src/y.rs", 5, "codex");
    other.category = Some("security".into());
    assert_eq!(carry_forward(&prev, vec![other]).len(), 3);
}

// --- compatibility (acceptance) ---

#[test]
fn the_existing_fixture_parses_and_reserializes_unchanged() {
    const FIXTURE: &str =
        include_str!("../../ui/src/components/factory/recipe/claudetteJson.fixture.json");
    let file: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let written = file["factory"]["recipe"].clone();
    let recipe: Recipe = serde_json::from_value(written.clone()).unwrap();
    assert_eq!(serde_json::to_value(&recipe).unwrap(), written);
    assert!(recipe.roles.iter().all(|r| r.review_loop.is_none()));
}

#[test]
fn a_recipe_without_loops_serializes_without_the_new_keys() {
    let text = serde_json::to_string(&default_recipe()).unwrap();
    assert!(!text.contains("review_loop"), "{text}");
    assert!(!text.contains("\"prompt\":null"), "{text}");
    let back: Recipe = serde_json::from_str(&text).unwrap();
    assert_eq!(back, default_recipe());
    assert!(review_role(&default_recipe()).review_loop.is_none());
}

#[test]
fn a_recipe_with_a_loop_round_trips() {
    let recipe = templates::builtin_templates().remove(0).recipe;
    let text = serde_json::to_string(&recipe).unwrap();
    assert_eq!(serde_json::from_str::<Recipe>(&text).unwrap(), recipe);
    // `agent` is accepted for `backend_id` in a recipe too.
    let a: RecipeAgent = serde_json::from_str(r#"{"agent": "codex"}"#).unwrap();
    assert_eq!(a.backend_id.as_deref(), Some("codex"));
}

#[test]
fn builtin_templates_never_become_the_new_factory_default() {
    assert_eq!(recipe::recipe_for_new_factory(None, &[]), default_recipe());
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::Database::open(&dir.path().join("claudette.db")).unwrap();
    assert!(recipe::load_recipe_templates(&db).unwrap().is_empty());
}

#[test]
fn fix_without_a_loop_changes_nothing_and_warns() {
    let n = normalize(&input(serde_json::json!({
        "reviewers": [{"agent": "codex"}],
        "fix": "fresh"
    })))
    .unwrap();
    assert_eq!(n.patch.review_loop, None);
    assert_eq!(
        n.warnings,
        vec![RecipeIssue::FixWithoutLoop {
            role: SHORTHAND_ROLE.into()
        }]
    );
    assert!(n.warnings[0].is_warning());
    // With a loop, `fix` is the loop's fixer.
    let n = normalize(&input(serde_json::json!({"fix": "fresh", "loop": {}}))).unwrap();
    assert_eq!(n.warnings, vec![]);
    assert_eq!(n.patch.review_loop.unwrap().fix, FixMode::Fresh);
}

#[test]
fn a_repo_review_section_patches_the_owners_template_not_the_default() {
    let mut template = default_recipe();
    template.guidance = "the owner's".into();
    template
        .roles
        .iter_mut()
        .find(|r| r.kind == RoleKind::Lead)
        .unwrap()
        .agents = vec![RecipeAgent {
        backend_id: Some("anthropic".into()),
        model: Some("lead-model".into()),
        ..RecipeAgent::default()
    }];
    let templates = [recipe::RecipeTemplate {
        name: "Mine".into(),
        recipe: template.clone(),
    }];

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".claudette.json"), BOARD_JSON).unwrap();
    let config = crate::config::load_config(dir.path()).unwrap().unwrap();
    let picked = recipe::recipe_for_new_factory(Some(&config), &templates);

    assert_eq!(picked.guidance, "the owner's");
    let lead = picked
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Lead)
        .unwrap();
    assert_eq!(lead.agents[0].model.as_deref(), Some("lead-model"));
    // Every role but review is the template's.
    for (a, b) in picked.roles.iter().zip(&template.roles) {
        if a.kind != RoleKind::Review {
            assert_eq!(a, b);
        }
    }
    let review = review_role(&picked);
    assert_eq!(review.agents.len(), 3);
    assert_eq!(review.review_loop.as_ref().unwrap().auto_rounds, 3);
    assert_eq!(validate_recipe(&picked), vec![]);

    // No template: the default, patched the same way.
    let picked = recipe::recipe_for_new_factory(Some(&config), &[]);
    assert_eq!(review_role(&picked).agents.len(), 3);
    // No `.claudette.json`: the template untouched.
    assert_eq!(recipe::recipe_for_new_factory(None, &templates), template);
}
