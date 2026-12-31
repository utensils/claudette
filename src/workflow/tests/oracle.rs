//! Judges what a run starts from the walk's own history. It knows which steps
//! say they need approval, which gates are about a commit and which steps
//! write, and no rule about what leads where, so it cannot repeat a mistake in
//! such a rule.

use std::collections::BTreeSet;

use super::*;

pub(super) struct Marks {
    /// Command and scm steps that do not say `needs_approval: false`.
    guarded: BTreeSet<String>,
    writes: BTreeSet<String>,
    /// Gates whose answers are about a commit.
    gates: BTreeSet<String>,
}

impl Marks {
    pub(super) fn new(def: &Value) -> Self {
        let named = |wanted: &dyn Fn(&Value) -> bool| {
            let steps = def["steps"].as_object().unwrap().iter();
            let wanted = steps.filter(|(_, step)| wanted(step));
            wanted.map(|(name, _)| name.clone()).collect()
        };
        Self {
            guarded: named(&|s| {
                (s["type"] == "command" || s["type"] == "scm") && s["needs_approval"] != false
            }),
            writes: named(&|s| s["access"] == "write"),
            gates: named(&|s| {
                s["type"] == "gate"
                    && (s["stage"] == "awaiting_approval" || !s["requires"].is_null())
            }),
        }
    }
}

/// The latest answer at a commit gate, and what ended it, if anything did.
#[derive(Debug, Clone)]
struct Answer {
    answer: String,
    over: Option<&'static str>,
}

/// One order of events through a run.
#[derive(Clone)]
pub(super) struct Walk {
    pub(super) state: RunState,
    /// Actions waiting for a result or an answer.
    pub(super) open: Vec<Action>,
    head: Option<String>,
    latest: Option<Answer>,
    /// A command or scm action gave no result, and nobody answered since.
    unanswered: bool,
    pub(super) trail: Vec<Event>,
    /// Actions of steps that need approval.
    pub(super) judged: usize,
}

impl Walk {
    pub(super) fn start(workflow: &Workflow, marks: &Marks) -> Result<Self, String> {
        let mut walk = Self {
            state: RunState::new(commit("c0")),
            open: Vec::new(),
            head: commit("c0"),
            latest: None,
            unanswered: false,
            trail: Vec::new(),
            judged: 0,
        };
        walk.step(workflow, marks, Event::Start)?;
        Ok(walk)
    }

    fn over(&mut self, why: &'static str) {
        if let Some(latest) = &mut self.latest {
            latest.over.get_or_insert(why);
        }
    }

    /// Apply `event`, and judge what it starts. The error says what was wrong.
    pub(super) fn step(
        &mut self,
        workflow: &Workflow,
        marks: &Marks,
        event: Event,
    ) -> Result<(), String> {
        match &event {
            Event::CommitChanged { commit }
            | Event::ChooseAgain { commit, .. }
            | Event::Finished { commit, .. } => {
                if self.head != *commit || commit.is_none() {
                    self.head.clone_from(commit);
                    self.over("moved");
                }
            }
            Event::Failed { action, .. } => {
                let failed = self.open.iter().find(|a| a.id == *action).unwrap();
                self.unanswered |= !matches!(
                    failed.kind,
                    ActionKind::RunAgent { .. } | ActionKind::ChooseAgents { .. }
                );
            }
            Event::Answered { action, answer } => {
                self.unanswered = false;
                let asked = self.open.iter().find(|a| a.id == *action).unwrap();
                let ActionKind::AskOwner { missing, .. } = &asked.kind else {
                    panic!("answered {asked:?}");
                };
                let counts = answer != "approve" || (missing.is_empty() && self.head.is_some());
                if marks.gates.contains(&asked.step) && !action.ends_with("ask_owner") && counts {
                    self.latest = Some(Answer {
                        answer: answer.clone(),
                        over: self.head.is_none().then_some("no commit"),
                    });
                }
            }
            _ => {}
        }
        let t = apply(workflow, &self.state, &event);
        self.trail.push(event.clone());
        assert_eq!(t.ignored, None, "{:#?}", self.trail);
        self.state = t.state;
        if let Event::Finished { action, .. }
        | Event::Answered { action, .. }
        | Event::CommitFailed { action, .. }
        | Event::Failed { action, .. } = &event
        {
            self.open.retain(|a| a.id != *action);
        }
        for action in t.actions {
            match &action.kind {
                ActionKind::Cancel { target } => {
                    self.open.retain(|a| a.id != *target);
                    continue;
                }
                ActionKind::RunAgent { .. } if marks.writes.contains(&action.step) => {
                    self.over("written");
                }
                ActionKind::AskOwner { .. }
                    if marks.gates.contains(&action.step) && !action.id.ends_with("ask_owner") =>
                {
                    self.over("asked again");
                }
                ActionKind::RunCommand { .. } | ActionKind::RunScm { .. } => {
                    self.judge(marks, &action)?;
                }
                _ => {}
            }
            self.open.push(action);
        }
        Ok(())
    }

    fn judge(&mut self, marks: &Marks, action: &Action) -> Result<(), String> {
        let step = &action.step;
        if action.commit != self.head {
            return Err(format!("{step}: not on the head"));
        }
        if self.unanswered {
            return Err(format!("{step}: after a failure nobody answered"));
        }
        if !marks.guarded.contains(step) {
            return Ok(());
        }
        self.judged += 1;
        match &self.latest {
            Some(Answer { over: None, .. }) => Ok(()),
            None => Err(format!("{step}: nobody answered")),
            Some(Answer {
                answer,
                over: Some(why),
            }) => Err(format!("{step}: after `{answer}`, then {why}")),
        }
    }

    /// Every event that can come next. New commits are named after `n`.
    pub(super) fn next_events(&self, workflow: &Workflow, n: usize) -> Vec<Event> {
        let new = format!("n{n}");
        let mut events = vec![moved(&new)];
        if self.head.is_some() {
            events.push(Event::CommitChanged { commit: None });
        }
        for action in &self.open {
            let step = &workflow.definition().steps[&action.step];
            if let ActionKind::AskOwner { answers, .. } = &action.kind {
                events.extend(answers.iter().map(|a| answered(&action.id, a)));
                continue;
            }
            for outcome in step.on().keys() {
                let at = match step.writes() {
                    true => Some(new.clone()),
                    false => self.head.clone(),
                };
                events.push(Event::Finished {
                    action: action.id.clone(),
                    outcome: outcome.clone(),
                    commit: at,
                });
            }
            // A result may also lose the head, or report a move first.
            if let Some(outcome) = step.on().keys().next() {
                // A step that writes may also leave the commit as it was.
                let same = step.writes().then(|| self.head.clone());
                for at in [None, Some(new.clone())].into_iter().chain(same) {
                    events.push(Event::Finished {
                        action: action.id.clone(),
                        outcome: outcome.clone(),
                        commit: at,
                    });
                }
            }
            events.push(failed(&action.id));
            if step.writes() && matches!(action.kind, ActionKind::RunAgent { .. }) {
                events.push(Event::CommitFailed {
                    action: action.id.clone(),
                    reason: "a hook said no".into(),
                });
            }
        }
        events
    }
}
