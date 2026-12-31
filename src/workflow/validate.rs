//! Checks a definition and wraps it as a [`Workflow`].

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::error::DefinitionError;
use super::format::{
    APPROVE, ASK_OWNER, AgentsStep, Combine, Definition, FORMAT_VERSION, GateStep, LUA_PREFIX,
    Report, Step,
};
use super::text::{self, MAX_DESCRIPTION_CHARS, MAX_TITLE_CHARS};
use crate::bots::model::handle_key;
use crate::model::factory_review_loop::MAX_AUTO_ROUNDS;

/// Highest `max_rounds` and `retry`: the same bound factory review loops have.
pub const MAX_ROUNDS: u32 = MAX_AUTO_ROUNDS;

/// Highest `timeout_minutes` of a command step: four hours.
pub const MAX_COMMAND_MINUTES: u32 = 240;

const STEP_TYPES: [&str; 5] = ["agents", "gate", "command", "scm", "end"];

/// A definition that passed every check. The engine takes nothing else, and
/// reading a stored one checks it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value", into = "Definition")]
pub struct Workflow(Definition);

impl Workflow {
    pub fn new(definition: Definition) -> Result<Self, Vec<DefinitionError>> {
        let errors = validate(&definition);
        if errors.is_empty() {
            Ok(Self(definition))
        } else {
            Err(errors)
        }
    }

    pub fn parse(json: &str) -> Result<Self, Vec<DefinitionError>> {
        let value: Value = serde_json::from_str(json).map_err(malformed)?;
        Self::from_value(value)
    }

    /// The version and step types are read before the typed parse, which
    /// would report either as an unnamed serde error.
    pub fn from_value(value: Value) -> Result<Self, Vec<DefinitionError>> {
        if value.is_object() {
            let version = value.get("version");
            if version.and_then(Value::as_u64) != Some(u64::from(FORMAT_VERSION)) {
                // Nothing else in another version can be judged.
                return Err(vec![DefinitionError::UnknownVersion {
                    found: as_written(version),
                }]);
            }
            let unknown = unknown_step_types(&value);
            if !unknown.is_empty() {
                return Err(unknown);
            }
        }
        Self::new(serde_json::from_value(value).map_err(malformed)?)
    }

    pub fn definition(&self) -> &Definition {
        &self.0
    }
}

impl TryFrom<Value> for Workflow {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, String> {
        Self::from_value(value).map_err(|errors| {
            let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
            lines.join("; ")
        })
    }
}

impl From<Workflow> for Definition {
    fn from(workflow: Workflow) -> Self {
        workflow.0
    }
}

fn malformed(error: serde_json::Error) -> Vec<DefinitionError> {
    vec![DefinitionError::Malformed {
        message: error.to_string(),
    }]
}

fn as_written(value: Option<&Value>) -> String {
    value.map_or_else(|| "none".to_string(), Value::to_string)
}

fn unknown_step_types(value: &Value) -> Vec<DefinitionError> {
    let Some(steps) = value.get("steps").and_then(Value::as_object) else {
        return Vec::new();
    };
    steps
        .iter()
        .filter(|(_, step)| step.is_object())
        .filter_map(|(name, step)| {
            let found = step.get("type");
            let known = found
                .and_then(Value::as_str)
                .is_some_and(|t| STEP_TYPES.contains(&t));
            (!known).then(|| DefinitionError::UnknownStepType {
                step: name.clone(),
                found: as_written(found),
            })
        })
        .collect()
}

/// Every problem with a definition; empty when it can run.
pub fn validate(def: &Definition) -> Vec<DefinitionError> {
    if def.version != FORMAT_VERSION {
        return vec![DefinitionError::UnknownVersion {
            found: def.version.to_string(),
        }];
    }
    let mut errors = Vec::new();
    check_text(None, "title", def.title.as_deref(), &mut errors);
    check_text(None, "description", def.description.as_deref(), &mut errors);
    if !def.steps.contains_key(&def.start) {
        errors.push(DefinitionError::MissingStart {
            start: def.start.clone(),
        });
    }
    check_target(
        def,
        "defaults",
        "failed",
        &def.defaults.failed.then,
        &mut errors,
    );
    check_range(
        "defaults",
        "retry",
        def.defaults.failed.retry,
        0..=MAX_ROUNDS,
        &mut errors,
    );
    for (name, step) in &def.steps {
        check_step(def, name, step, &mut errors);
    }
    // The graph checks follow targets, so they need every target to exist.
    if !errors
        .iter()
        .any(|e| matches!(e, DefinitionError::UnknownTarget { .. }))
    {
        errors.extend(steps_with_no_end(def));
        errors.extend(unlimited_loop(def));
        errors.extend(before_any_gate(def));
        errors.extend(never_approved(def));
        // Meaningful only for steps that pass on their own.
        if errors.is_empty() && !can_finish(def) {
            errors.push(DefinitionError::NeverFinishes);
        }
    }
    errors
}

fn check_target(
    def: &Definition,
    step: &str,
    outcome: &str,
    target: &str,
    errors: &mut Vec<DefinitionError>,
) {
    if target != ASK_OWNER && !def.steps.contains_key(target) {
        errors.push(DefinitionError::UnknownTarget {
            step: step.into(),
            outcome: outcome.into(),
            target: target.into(),
        });
    }
}

fn check_text(
    step: Option<&str>,
    field: &str,
    value: Option<&str>,
    errors: &mut Vec<DefinitionError>,
) {
    let max = match field {
        "description" => MAX_DESCRIPTION_CHARS,
        _ => MAX_TITLE_CHARS,
    };
    if let Some(problem) = value.and_then(|value| text::problem(value, max)) {
        errors.push(DefinitionError::BadText {
            step: step.map(str::to_string),
            field: field.into(),
            problem,
            max,
        });
    }
}

fn check_range(
    step: &str,
    field: &str,
    value: u32,
    allowed: RangeInclusive<u32>,
    errors: &mut Vec<DefinitionError>,
) {
    if !allowed.contains(&value) {
        errors.push(DefinitionError::LimitOutOfRange {
            step: step.into(),
            field: field.into(),
            value,
            min: *allowed.start(),
            max: *allowed.end(),
        });
    }
}

fn check_step(def: &Definition, name: &str, step: &Step, errors: &mut Vec<DefinitionError>) {
    if name == ASK_OWNER {
        errors.push(DefinitionError::ReservedName { step: name.into() });
    }
    check_text(Some(name), "title", step.title(), errors);
    for (outcome, target) in step.on() {
        check_target(def, name, outcome, target, errors);
        if step
            .outcomes()
            .is_some_and(|known| !known.contains(&outcome.as_str()))
        {
            errors.push(DefinitionError::UnknownOutcome {
                step: name.into(),
                outcome: outcome.clone(),
            });
        }
    }
    let nothing_to_run = match step {
        Step::Agents(agents) => {
            check_agents(def, name, agents, errors);
            false
        }
        Step::Gate(gate) => {
            check_gate(def, name, gate, errors);
            false
        }
        Step::Command(command) => {
            if let Some(minutes) = command.timeout_minutes {
                let allowed = 1..=MAX_COMMAND_MINUTES;
                check_range(name, "timeout_minutes", minutes, allowed, errors);
            }
            command.run.first().is_none_or(|p| p.trim().is_empty())
        }
        Step::Scm(scm) => scm.action.trim().is_empty(),
        Step::End(_) => false,
    };
    if nothing_to_run {
        errors.push(DefinitionError::NothingToRun { step: name.into() });
    }
}

fn check_agents(
    def: &Definition,
    name: &str,
    step: &AgentsStep,
    errors: &mut Vec<DefinitionError>,
) {
    let id = || name.to_string();
    match &step.choose {
        Some(_) if !step.agents.is_empty() => {
            errors.push(DefinitionError::UseAndChoose { step: id() });
        }
        Some(choose) => {
            if choose
                .strip_prefix(LUA_PREFIX)
                .is_none_or(|plugin| plugin.trim().is_empty())
            {
                errors.push(DefinitionError::BadChoose {
                    step: id(),
                    choose: choose.clone(),
                });
            }
        }
        None => errors.extend(check_roster(name, step, &step.agents).err()),
    }
    if step.combine == Some(Combine::Findings) && step.report() != Report::Findings {
        errors.push(DefinitionError::CombineWithoutFindings { step: id() });
    }
    if let Some(session) = &step.session
        && !matches!(def.steps.get(session), Some(Step::Agents(_)))
    {
        errors.push(DefinitionError::UnknownSession {
            step: id(),
            session: session.clone(),
        });
    }
    if let Some(max) = step.max_rounds {
        check_range(name, "max_rounds", max, 1..=MAX_ROUNDS, errors);
    }
    if let Some(exhausted) = &step.exhausted {
        check_target(def, name, "exhausted", exhausted, errors);
        if step.max_rounds.is_none() {
            errors.push(DefinitionError::ExhaustedWithoutLimit { step: id() });
        }
    }
}

/// Whether `step` may run `agents`: those it names, or those a plugin chose.
pub(super) fn check_roster(
    name: &str,
    step: &AgentsStep,
    agents: &[String],
) -> Result<(), DefinitionError> {
    if agents.is_empty() || agents.iter().any(|a| a.trim().is_empty()) {
        return Err(DefinitionError::NoAgents { step: name.into() });
    }
    let mut seen = BTreeSet::new();
    if let Some(agent) = agents.iter().find(|a| !seen.insert(handle_key(a))) {
        return Err(DefinitionError::DuplicateAgent {
            step: name.into(),
            agent: agent.clone(),
        });
    }
    if step.access == super::format::Access::Write && agents.len() > 1 {
        return Err(DefinitionError::WriteStepWithSeveralAgents {
            step: name.into(),
            agents: agents.to_vec(),
        });
    }
    Ok(())
}

fn check_gate(def: &Definition, name: &str, gate: &GateStep, errors: &mut Vec<DefinitionError>) {
    if let Some(requires) = &gate.requires {
        if requires.is_empty() {
            errors.push(DefinitionError::EmptyRequires { step: name.into() });
        }
        for required in requires {
            let step = def.steps.get(required);
            if step.is_some_and(Step::needs_approval) {
                errors.push(DefinitionError::RequirementNeedsApproval {
                    step: name.into(),
                    requires: required.clone(),
                });
            } else if !step.is_some_and(Step::is_evidence) {
                errors.push(DefinitionError::UnknownRequirement {
                    step: name.into(),
                    requires: required.clone(),
                });
            }
        }
    }
    if gate.approves_commit() && !gate.on.contains_key(APPROVE) {
        errors.push(DefinitionError::NoApproveOutcome { step: name.into() });
    }
}

/// Follows only what the definition says a result leads to. The failure
/// target is left out: a step that ends only by failing has no way to end.
fn steps_with_no_end(def: &Definition) -> Vec<DefinitionError> {
    let mut ends: BTreeSet<&str> = def
        .steps
        .iter()
        .filter(|(_, step)| matches!(step, Step::End(_)))
        .map(|(name, _)| name.as_str())
        .collect();
    loop {
        let before = ends.len();
        for (name, step) in &def.steps {
            let mut targets = step
                .on()
                .values()
                .map(String::as_str)
                .chain(reachable_exhausted(def, name, step));
            if targets.any(|t| ends.contains(t)) {
                ends.insert(name);
            }
        }
        if ends.len() == before {
            break;
        }
    }
    def.steps
        .keys()
        .filter(|name| !ends.contains(name.as_str()))
        .map(|name| DefinitionError::NoWayToEnd { step: name.clone() })
        .collect()
}

/// `step`'s `exhausted`, if results alone can bring the run there: the step is
/// on a loop, and the loop enters it from something other than a gate. A gate
/// that leads straight to the step raises its limit instead of reaching it.
fn reachable_exhausted<'a>(def: &'a Definition, name: &str, step: &'a Step) -> Option<&'a str> {
    let (_, exhausted) = step.limit()?;
    let mut seen = BTreeSet::from([name]);
    let mut next = vec![name];
    while let Some(from) = next.pop() {
        let from = def.steps.get(from)?;
        for target in from.on().values() {
            if target == name && !matches!(from, Step::Gate(_)) {
                return Some(exhausted);
            }
            // `ask_owner` is no step, and its retry is a person's choice too.
            if def.steps.contains_key(target) && seen.insert(target) {
                next.push(target);
            }
        }
    }
    None
}

/// Steps that need approval where nobody could have given it.
fn before_any_gate(def: &Definition) -> impl Iterator<Item = DefinitionError> {
    let unasked = def.unasked().into_iter();
    unasked
        .filter(|name| def.steps.get(*name).is_some_and(Step::needs_approval))
        .map(|name| DefinitionError::NeedsApprovalBeforeGate { step: name.into() })
}

/// Approvals that no run could give or use. See `outdate` in the engine: a step
/// that writes makes every earlier result and approval stale.
fn never_approved(def: &Definition) -> Vec<DefinitionError> {
    let mut errors = Vec::new();
    for (name, step) in &def.steps {
        let Step::Gate(gate) = step else { continue };
        if !gate.approves_commit() {
            continue;
        }
        let before = def.before(name);
        // One that is no check or review already has its own error.
        let needs: Vec<String> = def
            .approval_needs(name)
            .into_iter()
            .filter(|need| def.steps.get(need).is_some_and(Step::is_evidence))
            .collect();
        // Two that write take turns making each other's result stale.
        let writers = needs.iter().filter(|n| def.steps[*n].writes()).count();
        for requires in needs {
            let step = name.clone();
            if !before.contains(&requires.as_str()) {
                errors.push(DefinitionError::RequirementNotBefore { step, requires });
            } else if !def.result_reaches(&requires, name)
                || (writers > 1 && def.steps[&requires].writes())
            {
                errors.push(DefinitionError::RequirementAlwaysStale { step, requires });
            }
        }
        for late in def.never_approved_after(name) {
            errors.push(DefinitionError::ApprovalAlwaysStale {
                step: late.into(),
                gate: name.clone(),
            });
        }
    }
    errors
}

/// Whether some run gets to an `end`, going to a gate wherever the engine
/// would (see `undecided` there): before a step that needs approval while no
/// answer stands. Generous where it cannot tell: any result may happen, and
/// failing may be the way to finish.
fn can_finish(def: &Definition) -> bool {
    // Each step with whether an answer about the commit stands as it begins.
    let mut seen = BTreeSet::new();
    let mut next = vec![(def.start.as_str(), false)];
    while let Some((name, answered)) = next.pop() {
        let Some(step) = def.steps.get(name) else {
            continue; // `ask_owner`, whose retry is no new way.
        };
        if step.needs_approval() && !answered {
            // Without one that covers it, the run asks where it did before.
            let gates = def.commit_gates();
            let covers = gates.filter(|gate| def.covered(gate, None).contains(&name));
            next.extend(covers.map(|gate| (gate, false)));
            continue;
        }
        let gate = matches!(step, Step::Gate(gate) if gate.approves_commit());
        let answered = gate || (answered && !step.writes());
        if !seen.insert((name, answered)) {
            continue;
        }
        let failed = match step {
            Step::End(_) => return true,
            Step::Gate(_) => None,
            _ => Some(def.defaults.failed.then.as_str()),
        };
        let targets = step.on().values().map(String::as_str);
        // Whatever uses the limit up: a failure's target may lead back too.
        let exhausted = step.limit().map(|(_, exhausted)| exhausted);
        let targets = targets.chain(exhausted).chain(failed);
        next.extend(targets.map(|target| (target, answered)));
    }
    false
}

/// A run that never stops must, after a while, pass only through steps whose
/// limit is used up, and those lead nowhere but `exhausted`. So it is enough
/// to look for a cycle with every limit already used up. That also catches a
/// loop whose `exhausted` leads back into itself. Gates wait for a person, so
/// nothing automatic goes past them.
fn unlimited_loop(def: &Definition) -> Option<DefinitionError> {
    let edges: BTreeMap<&str, Vec<&str>> = def
        .steps
        .iter()
        .map(|(name, step)| {
            let targets = match (step, step.limit()) {
                (Step::Gate(_) | Step::End(_), _) => Vec::new(),
                (_, Some((_, exhausted))) => vec![exhausted],
                (_, None) => step
                    .on()
                    .values()
                    .map(String::as_str)
                    .chain([def.defaults.failed.then.as_str()])
                    .collect(),
            };
            (name.as_str(), targets)
        })
        .collect();
    // Drop steps that lead only to dropped steps. What is left is on a cycle
    // or leads into one; doing the same backwards leaves the cycles.
    let mut left: BTreeSet<&str> = edges.keys().copied().collect();
    loop {
        let keep: BTreeSet<&str> = left
            .iter()
            .copied()
            .filter(|name| edges[name].iter().any(|t| left.contains(t)))
            .filter(|name| left.iter().any(|from| edges[from].contains(name)))
            .collect();
        if keep.len() == left.len() {
            break;
        }
        left = keep;
    }
    (!left.is_empty()).then(|| DefinitionError::UnlimitedLoop {
        steps: left.into_iter().map(str::to_string).collect(),
    })
}
