//! Review loops: the one path every way of describing a review goes
//! through, and the pure rules the loop engine (T24) calls.
//!
//! - [`normalize`] turns a [`ReviewInput`] (the `.claudette.json`
//!   `factory.review` shorthand, the structured editor's payload, or what
//!   [`describe`] read from a sentence) into a [`ReviewPatch`] for the
//!   recipe's review role, reporting every problem as a [`RecipeIssue`].
//!   [`apply_patch`] folds it into a recipe.
//! - [`validate_role`] holds the loop and per-reviewer prompt checks
//!   `recipe::validate_recipe` runs on every role; [`check_reviewer_prompts`]
//!   adds the skill and command checks that need a lookup.
//! - [`growth_stops`], [`next_step`], [`count_open_blocking`] and
//!   [`carry_forward`] are the loop's rules, over numbers and findings.
//! - [`describe`] reads a sentence without calling a model.
//!
//! The model types are in `crate::model::factory_review_loop`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::factory::briefs::builtin_brief;
use crate::factory::recipe::{self, PromptVars, RecipeError, RecipeIssue, SkillLookup};
use crate::model::factory::FindingPriority;
use crate::model::factory_review_loop::{
    FixMode, GrowthNumbers, LedgerFinding, LoopReason, LoopScope, LoopStep, LoopThen,
    MAX_AUTO_ROUNDS, Rereview, ReviewLoop, StopRule, all_stop_rules,
};
use crate::model::{BlockingFinding, PromptSource, Recipe, RecipeAgent, RecipeRole, RoleKind};

/// The role name issues from the shorthand carry: its key in
/// `.claudette.json`.
pub const SHORTHAND_ROLE: &str = "review";

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// A reviewer or the merge run, as the shorthand writes it:
/// `{"agent": "codex", "model": "…", "prompt": {"builtin": "review"}}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemberInput {
    /// A backend id; `backend` and `backend_id` are accepted too, and
    /// `claude-code` / `claude` mean `anthropic`.
    #[serde(alias = "backend", alias = "backend_id")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PromptSource>,
    /// Keys this version does not know; reported, never used.
    #[serde(flatten, skip_serializing)]
    pub unknown: BTreeMap<String, Value>,
}

/// The loop as the shorthand writes it. Enum values are plain strings so
/// an unknown one is reported rather than failing the whole section.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_rounds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub then: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocking: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rereview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_early: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applies_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub described_as: Option<String>,
    #[serde(flatten, skip_serializing)]
    pub unknown: BTreeMap<String, Value>,
}

/// A review section: `.claudette.json`'s `factory.review`, the structured
/// editor's payload, or what [`describe`] read. Every field is optional;
/// [`apply_patch`] changes only what is set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewInput {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reviewers: Vec<MemberInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge: Option<MemberInput>,
    /// `same_session` or `fresh`; the same as `loop.fix`, which wins when
    /// both are set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    #[serde(rename = "loop", skip_serializing_if = "Option::is_none")]
    pub review_loop: Option<LoopInput>,
    #[serde(flatten, skip_serializing)]
    pub unknown: BTreeMap<String, Value>,
}

/// What a review section changes on the recipe's review role. An empty or
/// `None` field leaves the role's value alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReviewPatch {
    pub agents: Vec<RecipeAgent>,
    pub merge_agent: Option<RecipeAgent>,
    pub merge_prompt: Option<PromptSource>,
    pub review_loop: Option<ReviewLoop>,
}

/// A section that normalized: the patch, and the warnings (unknown keys)
/// that did not stop it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Normalized {
    pub patch: ReviewPatch,
    pub warnings: Vec<RecipeIssue>,
}

/// The canonical backend id for a spelling: `claude-code`, `claude_code`
/// and `claude` are `anthropic`; anything else is kept, trimmed.
pub fn canonical_backend(id: &str) -> String {
    let trimmed = id.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "claude-code" | "claude_code" | "claude code" | "claude" | "anthropic" => {
            "anthropic".to_string()
        }
        _ => trimmed.to_string(),
    }
}

/// A prompt as the shorthand may spell it, in the form the recipe stores:
/// `review` and `review-brief` name the `reviewer` brief, a command or
/// skill loses its leading `/`, and blank fields are unset.
pub fn canonical_prompt(prompt: &PromptSource) -> PromptSource {
    let clean = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let slashless = |s: &Option<String>| clean(s).map(|s| s.trim_start_matches('/').to_string());
    let builtin =
        clean(&prompt.builtin).map(|name| match name.strip_suffix("-brief").unwrap_or(&name) {
            "review" => "reviewer".to_string(),
            _ => name,
        });
    PromptSource {
        skill: slashless(&prompt.skill),
        command: slashless(&prompt.command),
        inline: clean(&prompt.inline),
        builtin,
        append: clean(&prompt.append),
    }
}

fn member_agent(input: &MemberInput) -> RecipeAgent {
    let clean = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    RecipeAgent {
        backend_id: clean(&input.agent).map(|a| canonical_backend(&a)),
        model: clean(&input.model),
        effort: clean(&input.effort),
        prompt: input.prompt.as_ref().map(canonical_prompt),
    }
}

fn report_unknown_keys(path: &str, keys: &BTreeMap<String, Value>, issues: &mut Vec<RecipeIssue>) {
    for key in keys.keys() {
        issues.push(RecipeIssue::UnknownKey {
            path: path.to_string(),
            key: key.clone(),
        });
    }
}

fn build_loop(input: &LoopInput, fix: Option<&str>, issues: &mut Vec<RecipeIssue>) -> ReviewLoop {
    let mut out = ReviewLoop::default();
    report_unknown_keys("review.loop", &input.unknown, issues);
    if let Some(n) = input.auto_rounds {
        match u32::try_from(n) {
            Ok(n) => out.auto_rounds = n,
            Err(_) => issues.push(RecipeIssue::AutoRoundsOutOfRange {
                role: SHORTHAND_ROLE.into(),
                value: n,
            }),
        }
    }
    if let Some(then) = &input.then {
        out.then = LoopThen::parse(then);
    }
    if let Some(list) = &input.blocking {
        out.blocking = Vec::new();
        for text in list {
            match parse_priority(text) {
                Some(p) if !out.blocking.contains(&p) => out.blocking.push(p),
                Some(_) => {}
                None => issues.push(RecipeIssue::UnknownLoopValue {
                    role: SHORTHAND_ROLE.into(),
                    field: "blocking".into(),
                    value: text.clone(),
                }),
            }
        }
        out.blocking.sort();
    }
    if let Some(rereview) = &input.rereview {
        out.rereview = Rereview::parse(rereview);
    }
    if let Some(list) = &input.stop_early {
        out.stop_early = Vec::new();
        for text in list {
            let rule = StopRule::parse(text);
            if !out.stop_early.contains(&rule) {
                out.stop_early.push(rule);
            }
        }
    }
    if let Some(fix) = input.fix.as_deref().or(fix) {
        out.fix = FixMode::parse(fix);
    }
    if let Some(scope) = &input.applies_to {
        out.applies_to = LoopScope::parse(scope);
    }
    out.described_as = input
        .described_as
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    out
}

fn parse_priority(text: &str) -> Option<FindingPriority> {
    match text.trim().to_ascii_uppercase().as_str() {
        "P0" => Some(FindingPriority::P0),
        "P1" => Some(FindingPriority::P1),
        "P2" => Some(FindingPriority::P2),
        "P3" => Some(FindingPriority::P3),
        _ => None,
    }
}

/// Turn a review section into the patch for the recipe's review role.
///
/// Every entry point goes through here, so a sentence, the editor and
/// `.claudette.json` produce the same role. `Err` carries every issue,
/// warnings included, when any is an error; `Ok` carries the warnings
/// (unknown keys) beside the patch. Issues name the role
/// [`SHORTHAND_ROLE`].
pub fn normalize(input: &ReviewInput) -> Result<Normalized, Vec<RecipeIssue>> {
    let mut issues = Vec::new();
    report_unknown_keys("review", &input.unknown, &mut issues);

    let mut agents = Vec::new();
    for (i, reviewer) in input.reviewers.iter().enumerate() {
        report_unknown_keys(
            &format!("review.reviewers[{i}]"),
            &reviewer.unknown,
            &mut issues,
        );
        agents.push(member_agent(reviewer));
    }

    let (merge_agent, merge_prompt) = match &input.merge {
        Some(merge) => {
            report_unknown_keys("review.merge", &merge.unknown, &mut issues);
            let mut agent = member_agent(merge);
            // The merge run's prompt is `merge.prompt`, never an agent's.
            let prompt = agent.prompt.take();
            (Some(agent), prompt)
        }
        None => (None, None),
    };

    // `fix` is a loop setting: without a loop there is no loop to set it
    // on, and the role keeps today's one review and one fix round.
    let review_loop = match &input.review_loop {
        Some(l) => Some(build_loop(l, input.fix.as_deref(), &mut issues)),
        None => {
            if input.fix.is_some() {
                issues.push(RecipeIssue::FixWithoutLoop {
                    role: SHORTHAND_ROLE.into(),
                });
            }
            None
        }
    };

    let patch = ReviewPatch {
        agents,
        merge_agent,
        merge_prompt,
        review_loop,
    };

    // The patched pieces get the checks any review role gets.
    let as_role = RecipeRole {
        id: SHORTHAND_ROLE.into(),
        kind: RoleKind::Review,
        agents: patch.agents.clone(),
        review_loop: patch.review_loop.clone(),
        ..RecipeRole::default()
    };
    validate_role(&as_role, &mut issues);
    if let Some(prompt) = &patch.merge_prompt {
        for name in recipe::builtin_names(prompt) {
            if builtin_brief(name).is_none() {
                issues.push(RecipeIssue::UnknownBuiltin {
                    role: SHORTHAND_ROLE.into(),
                    name: name.to_string(),
                });
            }
        }
    }

    if issues.iter().any(|i| !i.is_warning()) {
        Err(issues)
    } else {
        Ok(Normalized {
            patch,
            warnings: issues,
        })
    }
}

/// Fold a patch into the recipe's first review role, adding a review role
/// when the recipe has none. Returns the fields the patch set on a role
/// that already existed (`reviewers`, `merge`, `loop`), for the "review
/// wins" warning.
pub fn apply_patch(recipe: &mut Recipe, patch: &ReviewPatch) -> Vec<String> {
    let existing = recipe.roles.iter().position(|r| r.kind == RoleKind::Review);
    let index = existing.unwrap_or_else(|| {
        recipe.roles.push(RecipeRole {
            id: SHORTHAND_ROLE.into(),
            kind: RoleKind::Review,
            label: "Review".into(),
            permission: "review".into(),
            timeout_minutes: Some(recipe::DEFAULT_REVIEW_TIMEOUT_MINUTES),
            use_when: "Every change.".into(),
            ..RecipeRole::default()
        });
        recipe.roles.len() - 1
    });
    let role = &mut recipe.roles[index];
    let mut set = Vec::new();
    if !patch.agents.is_empty() {
        role.agents = patch.agents.clone();
        set.push("reviewers".to_string());
    }
    if patch.merge_agent.is_some() || patch.merge_prompt.is_some() {
        let merge = role.merge.get_or_insert_with(Default::default);
        if let Some(agent) = &patch.merge_agent {
            merge.agent = agent.clone();
        }
        if let Some(prompt) = &patch.merge_prompt {
            merge.prompt = prompt.clone();
        }
        set.push("merge".to_string());
    }
    if let Some(review_loop) = &patch.review_loop {
        role.review_loop = Some(review_loop.clone());
        set.push("loop".to_string());
    }
    if existing.is_some() { set } else { Vec::new() }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// The loop and per-reviewer prompt checks for one role, appended to
/// `issues`. `recipe::validate_recipe` calls this for every role.
pub fn validate_role(role: &RecipeRole, issues: &mut Vec<RecipeIssue>) {
    let id = || role.id.clone();
    if let Some(review_loop) = &role.review_loop {
        if role.kind != RoleKind::Review {
            issues.push(RecipeIssue::ReviewLoopOnNonReviewRole { role: id() });
        }
        validate_loop(&role.id, review_loop, issues);
    }

    let member_prompts: Vec<(usize, &PromptSource)> = role
        .agents
        .iter()
        .enumerate()
        .filter_map(|(i, a)| a.prompt.as_ref().map(|p| (i, p)))
        .collect();
    if role.kind == RoleKind::Review {
        for (reviewer, prompt) in member_prompts {
            for name in recipe::builtin_names(prompt) {
                if builtin_brief(name).is_none() {
                    issues.push(RecipeIssue::UnknownReviewerBuiltin {
                        role: id(),
                        reviewer,
                        name: name.to_string(),
                    });
                }
            }
        }
    } else if !member_prompts.is_empty() {
        issues.push(RecipeIssue::ReviewerPromptOnNonReviewRole { role: id() });
    }

    let fallback_prompt = role.fallback.iter().any(|a| a.prompt.is_some());
    let merge_agent_prompt = role
        .merge
        .as_ref()
        .is_some_and(|m| m.agent.prompt.is_some());
    if fallback_prompt || merge_agent_prompt {
        issues.push(RecipeIssue::PromptOnFallbackOrMergeAgent { role: id() });
    }
}

fn validate_loop(role: &str, review_loop: &ReviewLoop, issues: &mut Vec<RecipeIssue>) {
    if review_loop.auto_rounds == 0 || review_loop.auto_rounds > MAX_AUTO_ROUNDS {
        issues.push(RecipeIssue::AutoRoundsOutOfRange {
            role: role.into(),
            value: i64::from(review_loop.auto_rounds),
        });
    }
    if review_loop.blocking.is_empty() {
        issues.push(RecipeIssue::EmptyBlocking { role: role.into() });
    }
    let mut unknown = |field: &str, value: Option<&str>| {
        if let Some(value) = value {
            issues.push(RecipeIssue::UnknownLoopValue {
                role: role.into(),
                field: field.into(),
                value: value.into(),
            });
        }
    };
    let unknown_text = |known: bool, text: &str| (!known).then(|| text.to_string());
    unknown(
        "then",
        unknown_text(review_loop.then.is_known(), review_loop.then.as_str()).as_deref(),
    );
    unknown(
        "rereview",
        unknown_text(
            review_loop.rereview.is_known(),
            review_loop.rereview.as_str(),
        )
        .as_deref(),
    );
    for rule in &review_loop.stop_early {
        unknown(
            "stop_early",
            unknown_text(rule.is_known(), rule.as_str()).as_deref(),
        );
    }
    unknown(
        "fix",
        unknown_text(review_loop.fix.is_known(), review_loop.fix.as_str()).as_deref(),
    );
    unknown(
        "applies_to",
        unknown_text(
            review_loop.applies_to.is_known(),
            review_loop.applies_to.as_str(),
        )
        .as_deref(),
    );
}

/// Unknown skills and commands in review roles' per-reviewer prompts: the
/// same check a role's own prompt gets in `templates::check_prompts`.
pub fn check_reviewer_prompts(recipe: &Recipe, skills: &dyn SkillLookup) -> Vec<RecipeIssue> {
    let vars = PromptVars::default();
    let mut issues = Vec::new();
    for entry in recipe.roles.iter().filter(|r| r.kind == RoleKind::Review) {
        let Ok(role) = recipe::resolve_role(recipe, &entry.id) else {
            continue;
        };
        for (reviewer, agent) in role.agents.iter().enumerate() {
            if agent.prompt.is_none() {
                continue;
            }
            match recipe::render_member_prompt(&role, reviewer, &vars, skills) {
                Err(RecipeError::UnknownSkill(name)) => {
                    issues.push(RecipeIssue::UnknownReviewerSkill {
                        role: entry.id.clone(),
                        reviewer,
                        name,
                    })
                }
                Err(RecipeError::UnknownCommand(name)) => {
                    issues.push(RecipeIssue::UnknownReviewerCommand {
                        role: entry.id.clone(),
                        reviewer,
                        name,
                    })
                }
                _ => {}
            }
        }
    }
    issues
}

// ---------------------------------------------------------------------------
// Loop rules
// ---------------------------------------------------------------------------

/// The growth stops in `review_loop.stop_early` these numbers trip after
/// round `round` (1-based). The first two are evaluated from round 2 on;
/// a pre-existing P0 trips in any round.
pub fn growth_stops(review_loop: &ReviewLoop, round: u32, n: &GrowthNumbers) -> Vec<StopRule> {
    let enabled = |rule: &StopRule| review_loop.stop_early.contains(rule);
    let mut tripped = Vec::new();
    for rule in all_stop_rules() {
        if !enabled(&rule) {
            continue;
        }
        let trips = match rule {
            StopRule::FixOutgrowsChange => round >= 2 && n.fix_lines > n.original_lines,
            StopRule::FindingsOnFixCode => {
                round >= 2
                    && n.blocking > 0
                    && u64::from(n.blocking_on_fix_code) * 2 > u64::from(n.blocking)
            }
            StopRule::PreexistingP0 => n.preexisting_p0 > 0,
            StopRule::Unknown(_) => false,
        };
        if trips {
            tripped.push(rule);
        }
    }
    tripped
}

/// How many of a round's merged findings make another round needed: those
/// whose priority is in `blocking`. A finding with no priority (reports
/// filed before priorities existed) counts, so it is never waved through.
pub fn count_open_blocking(review_loop: &ReviewLoop, findings: &[BlockingFinding]) -> u32 {
    let count = findings
        .iter()
        .filter(|f| f.priority.is_none_or(|p| review_loop.blocking.contains(&p)))
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// What the loop does after round `round_just_finished` (1-based):
///
/// 1. no blocking findings → [`LoopStep::Converged`];
/// 2. any growth stop tripped → ask the owner, with the rules;
/// 3. fewer rounds run than `auto_rounds` plus the rounds the owner has
///    granted → fix, then review again (one yes buys exactly one round);
/// 4. otherwise by `then`: ask, stop, or accept with findings open. An
///    unknown `then` asks.
pub fn next_step(
    review_loop: &ReviewLoop,
    round_just_finished: u32,
    open_blocking: u32,
    stops: &[StopRule],
    owner_extra_rounds_granted: u32,
) -> LoopStep {
    if open_blocking == 0 {
        return LoopStep::Converged;
    }
    if !stops.is_empty() {
        return LoopStep::AskOwner {
            reason: LoopReason::Growth {
                rules: stops.to_vec(),
            },
        };
    }
    let allowed = review_loop
        .auto_rounds
        .saturating_add(owner_extra_rounds_granted);
    if round_just_finished < allowed {
        return LoopStep::FixThenReview;
    }
    let reason = LoopReason::RoundCap {
        rounds: round_just_finished,
    };
    match review_loop.then {
        LoopThen::Stop => LoopStep::Stop { reason },
        LoopThen::Continue => LoopStep::AcceptOpen,
        LoopThen::Ask | LoopThen::Unknown(_) => LoopStep::AskOwner { reason },
    }
}

fn same_finding(a: &LedgerFinding, b: &LedgerFinding) -> bool {
    (!a.id.is_empty() && a.id == b.id)
        || (a.path == b.path && a.line == b.line && a.category == b.category)
}

/// The ledger after a round: every earlier finding, with the ones the
/// round raised again marked `carried` (matched by id, or by path, line
/// and category), and the round's new findings appended. A carried
/// finding keeps its id, the round that first raised it, who raised it
/// and its dissent, with the new round's raisers and dissent added.
pub fn carry_forward(prev: &[LedgerFinding], round: Vec<LedgerFinding>) -> Vec<LedgerFinding> {
    let mut ledger = prev.to_vec();
    for finding in round {
        match ledger.iter_mut().find(|old| same_finding(old, &finding)) {
            Some(old) => {
                for who in finding.raised_by {
                    if !old.raised_by.contains(&who) {
                        old.raised_by.push(who);
                    }
                }
                for dissent in finding.dissent {
                    if !old.dissent.contains(&dissent) {
                        old.dissent.push(dissent);
                    }
                }
                old.priority = finding.priority.or(old.priority);
                old.on_fix_code = finding.on_fix_code;
                old.outcome = crate::model::factory_review_loop::FindingOutcome::Carried;
            }
            None => ledger.push(finding),
        }
    }
    ledger
}

// ---------------------------------------------------------------------------
// "Describe it"
// ---------------------------------------------------------------------------

/// A backend the sentence may name, by id or label.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogBackend {
    pub id: String,
    pub label: String,
}

/// The backends the owner has, beyond the built-in names (Claude, Claude
/// Code, Anthropic, Codex, Antigravity).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DescribeCatalog {
    pub backends: Vec<CatalogBackend>,
}

/// One line of what "Describe it" read or added. `topic` is the loop field
/// it is about, for the UI to localize; `text` is English.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DescribeLine {
    pub topic: String,
    pub text: String,
}

/// Something the sentence did not say. `default` is preselected and is
/// what `review` already holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DescribeQuestion {
    pub field: String,
    pub text: String,
    pub options: Vec<String>,
    pub default: String,
}

/// What [`describe`] read from a sentence.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Described {
    /// Empty when nothing was recognised.
    pub review: ReviewInput,
    pub understood: Vec<DescribeLine>,
    pub open_questions: Vec<DescribeQuestion>,
    pub added: Vec<DescribeLine>,
    pub issues: Vec<RecipeIssue>,
}

/// [`describe`] followed by [`normalize`]: what the "Describe it" command
/// returns. Nothing is saved.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DescribeResult {
    #[serde(flatten)]
    pub described: Described,
    /// `None` when nothing was recognised or the result did not normalize
    /// (its issues are in `issues`).
    pub patch: Option<ReviewPatch>,
}

/// Read a sentence and normalize what it says. `skills` is what the
/// repository offers: a reviewer's command or skill it lacks is an issue.
/// There is no patch when nothing was recognised, when the sentence itself
/// has a problem (an unknown agent, a command no agent runs), or when the
/// result does not normalize; the issues say why.
pub fn describe_and_normalize(
    text: &str,
    catalog: &DescribeCatalog,
    skills: &dyn SkillLookup,
) -> DescribeResult {
    let mut described = describe(text, catalog);
    if described.review == ReviewInput::default()
        || described.issues.iter().any(|i| !i.is_warning())
    {
        return DescribeResult {
            described,
            patch: None,
        };
    }
    let patch = match normalize(&described.review) {
        Ok(n) => {
            described.issues.extend(n.warnings);
            let mut recipe = recipe::default_recipe();
            apply_patch(&mut recipe, &n.patch);
            let unknown = check_reviewer_prompts(&recipe, skills);
            if unknown.is_empty() {
                Some(n.patch)
            } else {
                described.issues.extend(unknown);
                None
            }
        }
        Err(issues) => {
            described.issues.extend(issues);
            None
        }
    };
    DescribeResult { described, patch }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    /// `claude's`: names the author of the work, not a reviewer.
    Possessive(String),
    /// `/name`.
    Slash(String),
    /// `+`, `,` or `&`.
    Sep,
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    sentence: usize,
}

fn tokenize(text: &str) -> Vec<Token> {
    let text = text.replace(['\u{2019}', '\u{2018}'], "'").to_lowercase();
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut sentence = 0;
    let mut i = 0;
    let word_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '\'' | ':');
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '.' | '!' | '?' | ';') {
            sentence += 1;
            i += 1;
        } else if matches!(c, '+' | ',' | '&') {
            out.push(Token {
                tok: Tok::Sep,
                sentence,
            });
            i += 1;
        } else if c == '/' && chars.get(i + 1).is_some_and(|c| c.is_alphanumeric()) {
            let start = i + 1;
            i = start;
            while i < chars.len() && word_char(chars[i]) && chars[i] != '\'' {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            out.push(Token {
                tok: Tok::Slash(name.trim_end_matches(['-', ':']).to_string()),
                sentence,
            });
        } else if c.is_alphanumeric() {
            let start = i;
            while i < chars.len() && word_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let word = word.trim_end_matches(['-', ':']);
            let tok = match word.strip_suffix("'s") {
                Some(base) => Tok::Possessive(base.to_string()),
                None => Tok::Word(word.trim_end_matches('\'').to_string()),
            };
            out.push(Token { tok, sentence });
        } else {
            i += 1;
        }
    }
    out
}

fn word_at(tokens: &[Token], i: usize) -> Option<&str> {
    match tokens.get(i).map(|t| &t.tok) {
        Some(Tok::Word(w)) => Some(w),
        _ => None,
    }
}

fn number(word: &str) -> Option<u32> {
    if let Ok(n) = word.parse() {
        return Some(n);
    }
    const WORDS: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    WORDS
        .iter()
        .position(|w| *w == word)
        .map(|i| i as u32 + 1)
        .or(match word {
            "once" => Some(1),
            "twice" => Some(2),
            _ => None,
        })
}

/// A name the sentence can use for a backend, as lowercase words.
struct Alias {
    words: Vec<String>,
    backend: String,
    display: String,
}

fn aliases(catalog: &DescribeCatalog) -> Vec<Alias> {
    let mut list: Vec<Alias> = [
        ("claude code", "anthropic", "Claude Code"),
        ("claude", "anthropic", "Claude Code"),
        ("anthropic", "anthropic", "Claude Code"),
        ("codex", "codex", "Codex"),
        ("antigravity", "antigravity", "Antigravity"),
    ]
    .iter()
    .map(|(name, backend, display)| Alias {
        words: name.split_whitespace().map(str::to_string).collect(),
        backend: backend.to_string(),
        display: display.to_string(),
    })
    .collect();
    for backend in &catalog.backends {
        let id = backend.id.trim();
        if id.is_empty() {
            continue;
        }
        let display = if backend.label.trim().is_empty() {
            id.to_string()
        } else {
            backend.label.trim().to_string()
        };
        for name in [id, backend.label.trim()] {
            let words: Vec<String> = name
                .to_lowercase()
                .split_whitespace()
                .map(str::to_string)
                .collect();
            if !words.is_empty() && !list.iter().any(|a| a.words == words) {
                list.push(Alias {
                    words,
                    backend: canonical_backend(id),
                    display: display.clone(),
                });
            }
        }
    }
    // Longest names first, so "claude code" wins over "claude".
    list.sort_by_key(|a| std::cmp::Reverse(a.words.len()));
    list
}

/// An agent named at token `pos`.
struct Mention {
    pos: usize,
    end: usize,
    backend: String,
    display: String,
    possessive: bool,
    /// Named as the one who fixes or writes ("Claude fixes"), not a reviewer.
    fixer: bool,
    sentence: usize,
}

/// Verbs that make the agent before them the author or fixer.
const FIXER_VERBS: &[&str] = &[
    "fix",
    "fixes",
    "fixing",
    "fixed",
    "write",
    "writes",
    "wrote",
    "writing",
    "implement",
    "implements",
    "implemented",
    "implementing",
    "build",
    "builds",
    "built",
    "code",
    "codes",
    "address",
    "addresses",
    "incorporate",
    "incorporates",
];

/// Whether the word at `i` is negated by one of the two words before it in
/// its sentence ("don't stop", "do not ever ask", "never accept").
fn negated(tokens: &[Token], i: usize) -> bool {
    let sentence = tokens[i].sentence;
    (1..=2).any(|back| {
        i.checked_sub(back)
            .filter(|&j| tokens[j].sentence == sentence)
            .and_then(|j| word_at(tokens, j))
            .is_some_and(|w| {
                matches!(
                    w,
                    "don't"
                        | "dont"
                        | "do'nt"
                        | "not"
                        | "never"
                        | "no"
                        | "without"
                        | "doesn't"
                        | "won't"
                        | "can't"
                        | "cannot"
                        | "shouldn't"
                )
            })
    })
}

fn mention_at(tokens: &[Token], pos: usize, aliases: &[Alias]) -> Option<Mention> {
    'alias: for alias in aliases {
        let n = alias.words.len();
        let mut possessive = false;
        for (k, want) in alias.words.iter().enumerate() {
            let Some(token) = tokens.get(pos + k) else {
                continue 'alias;
            };
            match &token.tok {
                Tok::Word(w) if w == want => {}
                Tok::Possessive(w) if w == want && k + 1 == n => possessive = true,
                _ => continue 'alias,
            }
        }
        return Some(Mention {
            pos,
            end: pos + n,
            backend: alias.backend.clone(),
            display: alias.display.clone(),
            possessive,
            fixer: false,
            sentence: tokens[pos].sentence,
        });
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CmdKind {
    Command,
    Skill,
}

struct Cmd {
    pos: usize,
    kind: CmdKind,
    name: String,
    sentence: usize,
}

const STOPWORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "and",
    "or",
    "to",
    "for",
    "of",
    "it",
    "them",
    "this",
    "that",
    "these",
    "those",
    "me",
    "us",
    "you",
    "i",
    "my",
    "your",
    "our",
    "same",
    "all",
    "each",
    "every",
    "both",
    "then",
    "again",
    "review",
    "reviews",
    "reviewer",
    "reviewers",
    "agent",
    "agents",
    "findings",
    "finding",
    "work",
    "change",
    "changes",
    "code",
    "loop",
    "loops",
    "round",
    "rounds",
    "times",
    "with",
    "as",
    "on",
    "in",
    "at",
    "by",
    "is",
    "be",
    "if",
    "after",
    "before",
    "only",
    "up",
];

fn is_stopword(word: &str) -> bool {
    STOPWORDS.contains(&word) || number(word).is_some()
}

/// Read a sentence describing a review loop, without a model: which agents
/// review, which command or skill each uses, the round count, whether to
/// ask, and what happens after. What the sentence leaves open becomes an
/// open question with the default preselected (and already in `review`);
/// the growth stops are reported under `added`. Models are never set.
/// Nothing recognisable gives an empty `review` and an issue, never a
/// default loop.
pub fn describe(text: &str, catalog: &DescribeCatalog) -> Described {
    let tokens = tokenize(text);
    let aliases = aliases(catalog);
    let lower = text.to_lowercase();
    let has = |phrase: &str| lower.contains(phrase);
    let mut issues = Vec::new();

    // Agents and commands.
    let mut mentions = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if let Some(mut m) = mention_at(&tokens, i, &aliases) {
            let mut k = m.end;
            while matches!(
                word_at(&tokens, k),
                Some("then" | "will" | "should" | "can" | "must" | "to" | "also" | "then,")
            ) {
                k += 1;
            }
            m.fixer = !m.possessive
                && word_at(&tokens, k).is_some_and(|w| FIXER_VERBS.contains(&w))
                && tokens.get(k).is_some_and(|t| t.sentence == m.sentence);
            i = m.end;
            mentions.push(m);
        } else {
            i += 1;
        }
    }
    let mut cmds = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let next = word_at(&tokens, i + 1);
        let kind_from_next = match next {
            Some("skill") => Some(CmdKind::Skill),
            Some("command") => Some(CmdKind::Command),
            _ => None,
        };
        match &token.tok {
            Tok::Slash(name) if !name.is_empty() => cmds.push(Cmd {
                pos: i,
                kind: kind_from_next.unwrap_or(CmdKind::Command),
                name: name.clone(),
                sentence: token.sentence,
            }),
            Tok::Word(word)
                if kind_from_next.is_some()
                    && !is_stopword(word)
                    && !mentions.iter().any(|m| m.pos <= i && i < m.end) =>
            {
                cmds.push(Cmd {
                    pos: i,
                    kind: kind_from_next.unwrap_or(CmdKind::Command),
                    name: word.clone(),
                    sentence: token.sentence,
                })
            }
            _ => {}
        }
    }

    // Names in an agent list that are not agents ("use gpt-9 and codex").
    for (i, token) in tokens.iter().enumerate() {
        if !matches!(word_at(&tokens, i), Some("use" | "using" | "have" | "let")) {
            continue;
        }
        let sentence = token.sentence;
        let mut j = i + 1;
        loop {
            while matches!(word_at(&tokens, j), Some("the" | "a" | "an" | "both")) {
                j += 1;
            }
            if tokens.get(j).is_none_or(|t| t.sentence != sentence) {
                break;
            }
            if let Some(m) = mentions.iter().find(|m| m.pos == j) {
                j = m.end;
            } else if let Some(word) = word_at(&tokens, j) {
                let next = word_at(&tokens, j + 1);
                let names_a_command = matches!(next, Some("skill" | "command"));
                let after_sep = j > 0
                    && (matches!(tokens[j - 1].tok, Tok::Sep)
                        || word_at(&tokens, j - 1) == Some("and"));
                let before_sep = matches!(tokens.get(j + 1).map(|t| &t.tok), Some(Tok::Sep))
                    || matches!(
                        next,
                        Some("and" | "to" | "for" | "as" | "review" | "reviews")
                    )
                    || tokens.get(j + 1).is_none_or(|t| t.sentence != sentence);
                if is_stopword(word) || names_a_command || !(after_sep || before_sep) {
                    break;
                }
                issues.push(RecipeIssue::UnknownAgentName {
                    name: word.to_string(),
                });
                j += 1;
            } else {
                break;
            }
            let sep = matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::Sep))
                || word_at(&tokens, j) == Some("and");
            if !sep {
                break;
            }
            j += 1;
        }
    }

    // Reviewers: every agent named other than as the author or the fixer,
    // once each.
    let author = mentions.iter().find(|m| m.possessive);
    let fixer = mentions.iter().find(|m| m.fixer);
    let is_reviewer = |m: &&Mention| !m.possessive && !m.fixer;
    let mut reviewers: Vec<(&Mention, Option<PromptSource>)> = Vec::new();
    for m in mentions.iter().filter(is_reviewer) {
        if !reviewers.iter().any(|(r, _)| r.backend == m.backend) {
            reviewers.push((m, None));
        }
    }
    // Each command or skill goes to the nearest reviewer named in its
    // sentence, else the nearest named anywhere; ties go to the earlier.
    for cmd in &cmds {
        let distance = |m: &Mention| {
            let d = if m.pos <= cmd.pos {
                cmd.pos.saturating_sub(m.end - 1)
            } else {
                m.pos - cmd.pos
            };
            (m.sentence != cmd.sentence, d, m.pos > cmd.pos)
        };
        let nearest = mentions
            .iter()
            .filter(is_reviewer)
            .min_by_key(|m| distance(m));
        let Some(nearest) = nearest else {
            // Never dropped silently: say that no one runs it.
            let name = match cmd.kind {
                CmdKind::Command => format!("/{}", cmd.name),
                CmdKind::Skill => cmd.name.clone(),
            };
            if !issues
                .iter()
                .any(|i| matches!(i, RecipeIssue::CommandWithoutAgent { name: n } if *n == name))
            {
                issues.push(RecipeIssue::CommandWithoutAgent { name });
            }
            continue;
        };
        if let Some((_, prompt)) = reviewers
            .iter_mut()
            .find(|(r, _)| r.backend == nearest.backend)
            && prompt.is_none()
        {
            *prompt = Some(match cmd.kind {
                CmdKind::Command => PromptSource {
                    command: Some(cmd.name.clone()),
                    ..PromptSource::default()
                },
                CmdKind::Skill => PromptSource {
                    skill: Some(cmd.name.clone()),
                    ..PromptSource::default()
                },
            });
        }
    }

    // Round count: "3 times", "three rounds", "up to 3"; else "after 2".
    let count_word = |w: Option<&str>| {
        matches!(
            w,
            Some(
                "times"
                    | "time"
                    | "rounds"
                    | "round"
                    | "iterations"
                    | "passes"
                    | "loops"
                    | "cycles"
            )
        )
    };
    // Explicit counts win over "once"/"twice"; "once" opening a clause
    // ("Once Codex has reviewed it") is a conjunction, not a count.
    let explicit = (0..tokens.len()).find_map(|i| {
        let word = word_at(&tokens, i)?;
        if let Some(n) = number(word)
            && !matches!(word, "once" | "twice")
            && count_word(word_at(&tokens, i + 1))
        {
            return Some(n);
        }
        let limit = match (word, word_at(&tokens, i + 1), word_at(&tokens, i + 2)) {
            ("up", Some("to"), Some(n)) | ("at", Some("most"), Some(n)) => number(n),
            ("more", Some("than"), Some(n)) if i > 0 && word_at(&tokens, i - 1) == Some("no") => {
                number(n)
            }
            _ => None,
        };
        limit.filter(|_| !matches!(word_at(&tokens, i + 3), Some("agents" | "reviewers")))
    });
    let adverb = (0..tokens.len()).find_map(|i| match word_at(&tokens, i)? {
        "twice" => Some(2),
        "once" => {
            let opens_clause = i == 0
                || tokens[i - 1].sentence != tokens[i].sentence
                || matches!(tokens[i - 1].tok, Tok::Sep);
            let next_is_subject = mentions.iter().any(|m| m.pos == i + 1)
                || matches!(
                    word_at(&tokens, i + 1),
                    Some(
                        "the" | "it" | "a" | "we" | "you" | "i" | "they" | "all" | "every" | "each"
                    )
                );
            (!opens_clause && !next_is_subject).then_some(1)
        }
        _ => None,
    });
    let mut count = explicit.or(adverb);
    // "stop after 2", "after 3 ask me": a number after "after", when no
    // count was given otherwise and it does not count agents.
    if count.is_none() {
        count = (0..tokens.len()).find_map(|i| {
            if word_at(&tokens, i) != Some("after") {
                return None;
            }
            let n = word_at(&tokens, i + 1).and_then(number)?;
            (!matches!(
                word_at(&tokens, i + 2),
                Some("agents" | "reviewers" | "reviews" | "findings")
            ))
            .then_some(n)
        });
    }
    // What happens after.
    let any_word = |pred: &dyn Fn(usize, &str) -> bool| {
        (0..tokens.len()).any(|i| word_at(&tokens, i).is_some_and(|w| pred(i, w)))
    };
    let stop = any_word(&|i, w| {
        w == "stop" && word_at(&tokens, i + 1) != Some("early") && !negated(&tokens, i)
    });
    let ask = any_word(&|i, w| {
        w == "ask"
            && !negated(&tokens, i)
            && matches!(
                word_at(&tokens, i + 1),
                Some("me" | "us" | "if" | "whether" | "before" | "each" | "first" | "again")
            )
    }) || has("check with me");
    let accept = any_word(&|i, w| {
        (w == "accept" || (w == "move" && word_at(&tokens, i + 1) == Some("on")))
            && !negated(&tokens, i)
    });
    // "ask me every time": ask before every round after the first.
    let ask_every = ask
        && ["every time", "each time", "every round", "each round"]
            .iter()
            .any(|p| has(p));
    // "don't loop", "no loop": one review round and one fix round, as today.
    let no_loop =
        any_word(&|i, w| matches!(w, "loop" | "loops" | "looping") && negated(&tokens, i))
            || has("no loop");
    let then = if stop {
        Some(LoopThen::Stop)
    } else if ask {
        Some(LoopThen::Ask)
    } else if accept {
        Some(LoopThen::Continue)
    } else {
        None
    };
    let without_asking = has("without asking");

    if ask_every && count.is_none() {
        count = Some(1);
    }

    if reviewers.is_empty()
        && count.is_none()
        && then.is_none()
        && cmds.is_empty()
        && fixer.is_none()
        && !no_loop
    {
        issues.push(RecipeIssue::NothingUnderstood);
        return Described {
            review: ReviewInput::default(),
            understood: Vec::new(),
            open_questions: Vec::new(),
            added: Vec::new(),
            issues,
        };
    }

    let rereview = if [
        "only the fixes",
        "just the fixes",
        "fixes only",
        "delta",
        "only what changed",
    ]
    .iter()
    .any(|p| has(p))
    {
        Some(Rereview::Delta)
    } else if [
        "whole branch",
        "full branch",
        "entire branch",
        "full review",
    ]
    .iter()
    .any(|p| has(p))
    {
        Some(Rereview::Full)
    } else {
        None
    };
    let blocking = if ["any finding", "every finding", "all findings"]
        .iter()
        .any(|p| has(p))
    {
        Some(vec![
            FindingPriority::P0,
            FindingPriority::P1,
            FindingPriority::P2,
            FindingPriority::P3,
        ])
    } else {
        let mut list: Vec<FindingPriority> = tokens
            .iter()
            .filter_map(|t| match &t.tok {
                Tok::Word(w) => parse_priority(w),
                _ => None,
            })
            .collect();
        list.sort();
        list.dedup();
        (!list.is_empty()).then_some(list)
    };
    let fix = if ["fresh session", "new session", "fresh run", "fresh fixer"]
        .iter()
        .any(|p| has(p))
    {
        FixMode::Fresh
    } else {
        FixMode::SameSession
    };
    let applies_to = if has("risky") {
        LoopScope::RiskyOnly
    } else {
        LoopScope::EveryTask
    };
    let incorporate = ["incorporate", "merge", "combine", "fix"]
        .iter()
        .any(|p| has(p));

    let mut understood = Vec::new();
    let mut added = Vec::new();
    let mut questions = Vec::new();
    let line = |topic: &str, text: String| DescribeLine {
        topic: topic.into(),
        text,
    };

    // Reviewers.
    let reviewer_inputs: Vec<MemberInput> = reviewers
        .iter()
        .map(|(m, prompt)| MemberInput {
            agent: Some(m.backend.clone()),
            prompt: Some(prompt.clone().unwrap_or_else(|| PromptSource {
                builtin: Some("reviewer".into()),
                ..PromptSource::default()
            })),
            ..MemberInput::default()
        })
        .collect();
    if !reviewers.is_empty() {
        let parts: Vec<String> = reviewers
            .iter()
            .map(|(m, prompt)| match prompt {
                Some(PromptSource {
                    command: Some(c), ..
                }) => format!("{} with the /{c} command", m.display),
                Some(PromptSource { skill: Some(s), .. }) => {
                    format!("{} with the {s} skill", m.display)
                }
                _ => format!("{} with the review brief", m.display),
            })
            .collect();
        understood.push(line(
            "reviewers",
            format!("Reviewers: {}.", parts.join("; ")),
        ));
    } else {
        questions.push(DescribeQuestion {
            field: "reviewers".into(),
            text: "Which agents review? Until you name them, the recipe's reviewers are kept."
                .into(),
            options: Vec::new(),
            default: "keep".into(),
        });
    }
    if let Some(f) = fixer {
        understood.push(line(
            "fixer",
            format!(
                "{} fixes, so it is not a reviewer; fixes run on the implementing session, \
                 chosen by the implement role.",
                f.display
            ),
        ));
    }

    // Merge, when there is more than one reviewer.
    let merge = (reviewers.len() >= 2).then(|| {
        let backend = author
            .map(|a| a.backend.clone())
            .or_else(|| {
                reviewers
                    .iter()
                    .find(|(m, _)| m.backend == "anthropic")
                    .map(|(m, _)| m.backend.clone())
            })
            .unwrap_or_else(|| reviewers[0].0.backend.clone());
        let display = mentions
            .iter()
            .find(|m| m.backend == backend)
            .map(|m| m.display.clone())
            .unwrap_or_else(|| backend.clone());
        let text = format!(
            "Incorporate: findings from all {} reviewers merge into one list on {display}.",
            reviewers.len()
        );
        if incorporate {
            understood.push(line("merge", text));
        } else {
            added.push(line("merge", text));
        }
        MemberInput {
            agent: Some(backend),
            ..MemberInput::default()
        }
    });

    let fix_text = match fix {
        FixMode::Fresh => "Fix: a fresh Address findings run fixes them.",
        _ => "Fix: the implementing session fixes them.",
    };
    if incorporate || fix == FixMode::Fresh {
        understood.push(line("fix", fix_text.into()));
    } else {
        added.push(line("fix", fix_text.into()));
    }

    // Rounds and what follows.
    let auto_rounds = count.unwrap_or(1);
    match count {
        Some(n) => understood.push(line(
            "auto_rounds",
            format!(
                "Loop: review again after each fix, up to {n} round{}{}.",
                if n == 1 { "" } else { "s" },
                if without_asking {
                    " without asking"
                } else {
                    ""
                }
            ),
        )),
        None => questions.push(DescribeQuestion {
            field: "auto_rounds".into(),
            text: "How many rounds run without asking?".into(),
            options: vec!["1".into(), "2".into(), "3".into()],
            default: "1".into(),
        }),
    }
    let then_value = then.clone().unwrap_or(LoopThen::Ask);
    match &then {
        Some(LoopThen::Stop) => understood.push(line(
            "then",
            "Then: stop and ask you once what to do.".into(),
        )),
        Some(LoopThen::Continue) => understood.push(line(
            "then",
            "Then: accept the change with findings open and move on.".into(),
        )),
        Some(_) if ask_every && explicit.is_none() => understood.push(line(
            "then",
            "Then: ask you before every round after the first (the first round always runs)."
                .into(),
        )),
        Some(_) => understood.push(line(
            "then",
            "Then: ask you before each further round.".into(),
        )),
        None => questions.push(DescribeQuestion {
            field: "then".into(),
            text: "After those rounds, if findings are still open:".into(),
            options: vec!["ask".into(), "stop".into(), "continue".into()],
            default: "ask".into(),
        }),
    }
    match rereview {
        Some(Rereview::Full) => understood.push(line(
            "rereview",
            "Later rounds review the whole branch.".into(),
        )),
        Some(_) => understood.push(line(
            "rereview",
            "Later rounds review only the fixes.".into(),
        )),
        None => questions.push(DescribeQuestion {
            field: "rereview".into(),
            text: "Later rounds review:".into(),
            options: vec!["delta".into(), "full".into()],
            default: "delta".into(),
        }),
    }
    let blocking_list = blocking
        .clone()
        .unwrap_or_else(|| vec![FindingPriority::P0, FindingPriority::P1]);
    let priority_text = |list: &[FindingPriority]| {
        list.iter()
            .map(|p| format!("{p:?}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    match &blocking {
        Some(list) => understood.push(line(
            "blocking",
            format!("A round is needed for {} findings.", priority_text(list)),
        )),
        None => questions.push(DescribeQuestion {
            field: "blocking".into(),
            text: "A round is needed for:".into(),
            options: vec!["P0,P1".into(), "P0,P1,P2,P3".into()],
            default: "P0,P1".into(),
        }),
    }
    if applies_to == LoopScope::RiskyOnly {
        understood.push(line("applies_to", "Applies to risky tasks only.".into()));
    }
    added.push(line(
        "stop_early",
        "Stop early and ask if the fixes grow bigger than the change, most findings are on \
         fix code, or a P0 predates the change."
            .into(),
    ));

    let loop_topics = [
        "auto_rounds",
        "then",
        "rereview",
        "blocking",
        "applies_to",
        "stop_early",
    ];
    if no_loop {
        understood.retain(|l| !loop_topics.contains(&l.topic.as_str()));
        added.retain(|l| !loop_topics.contains(&l.topic.as_str()));
        questions.retain(|q| !loop_topics.contains(&q.field.as_str()));
        understood.push(line(
            "loop",
            "No loop: one review round and one fix round, as today.".into(),
        ));
    }

    let review = ReviewInput {
        reviewers: reviewer_inputs,
        merge,
        fix: None,
        review_loop: (!no_loop).then(|| LoopInput {
            auto_rounds: Some(i64::from(auto_rounds)),
            then: Some(then_value.as_str().to_string()),
            blocking: Some(blocking_list.iter().map(|p| format!("{p:?}")).collect()),
            rereview: Some(rereview.unwrap_or(Rereview::Delta).as_str().to_string()),
            stop_early: Some(
                all_stop_rules()
                    .iter()
                    .map(|r| r.as_str().to_string())
                    .collect(),
            ),
            fix: Some(fix.as_str().to_string()),
            applies_to: Some(applies_to.as_str().to_string()),
            described_as: Some(text.trim().to_string()),
            unknown: BTreeMap::new(),
        }),
        unknown: BTreeMap::new(),
    };

    Described {
        review,
        understood,
        open_questions: questions,
        added,
        issues,
    }
}

#[cfg(test)]
mod tests;
