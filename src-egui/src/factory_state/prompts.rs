//! One validation result per open recipe. Slow filesystem discovery on
//! an older edit must never enable Save or replace a newer preview.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::backend::factory::{FactoryCmd, PromptQuery, PromptReport};
use claudette::model::{Factory, Recipe};

pub const DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy)]
pub enum Scope<'a> {
    Template,
    Setup(&'a str),
    Factory(&'a Factory),
}

impl<'a> Scope<'a> {
    pub fn key(self) -> &'a str {
        match self {
            Self::Template => "settings-template",
            Self::Setup(_) => "setup",
            Self::Factory(f) => &f.id,
        }
    }
    fn repo(self) -> Option<&'a str> {
        match self {
            Self::Template => None,
            Self::Setup(repo) => Some(repo),
            Self::Factory(f) => Some(&f.repository_id),
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct Editors {
    next: u64,
    drafts: HashMap<String, Editor>,
}

#[derive(Debug, Clone, Default)]
pub struct Editor {
    pub role: String,
    pub merge: bool,
    pub result: Option<Result<Box<PromptReport>, String>>,
    names: Vec<String>,
    query: Option<PromptQuery>,
    due: Option<Instant>,
    ticket: Option<u64>,
}

#[derive(Debug, Default, Copy, Clone)]
pub struct Catalog<'a> {
    pub names: &'a [String],
    pub editor: Option<&'a Editor>,
    pub problems: &'a [claudette::factory::templates::PromptProblem],
}

impl Editors {
    pub fn get(&mut self, scope: Scope<'_>) -> &mut Editor {
        self.drafts.entry(scope.key().into()).or_default()
    }
    pub fn forget(&mut self, key: &str) {
        self.drafts.remove(key);
    }
    pub fn catalog(&self, key: &str) -> Catalog<'_> {
        let Some(draft) = self.drafts.get(key) else {
            return Catalog::default();
        };
        Catalog {
            names: &draft.names,
            editor: Some(draft),
            problems: match &draft.result {
                Some(Ok(report)) => &report.problems,
                _ => &[],
            },
        }
    }
    pub fn update(
        &mut self,
        scope: Scope<'_>,
        recipe: &Recipe,
        preview: bool,
        now: Instant,
    ) -> Option<FactoryCmd> {
        let draft = self.drafts.entry(scope.key().into()).or_default();
        let changed = draft
            .query
            .as_ref()
            .is_none_or(|q| q.recipe != *recipe || q.repository_id.as_deref() != scope.repo());
        if changed || preview {
            if draft
                .query
                .as_ref()
                .is_some_and(|q| q.repository_id.as_deref() != scope.repo())
            {
                draft.names.clear();
            }
            draft.query = Some(PromptQuery {
                recipe: recipe.clone(),
                repository_id: scope.repo().map(str::to_owned),
                factory_id: if let Scope::Factory(f) = scope {
                    Some(f.id.clone())
                } else {
                    None
                },
                preview: preview.then(|| (draft.role.clone(), draft.merge)),
            });
            draft.result = None;
            draft.ticket = None;
            draft.due = Some(if preview { now } else { now + DELAY });
        }
        if draft.due.is_some_and(|due| now >= due) {
            self.next += 1;
            draft.ticket = Some(self.next);
            draft.due = None;
            return Some(FactoryCmd::InspectPrompts {
                editor: scope.key().into(),
                ticket: self.next,
                query: Box::new(draft.query.clone()?),
            });
        }
        None
    }
    pub fn settle(
        &mut self,
        key: &str,
        ticket: u64,
        mut result: Result<Box<PromptReport>, String>,
    ) {
        if let Some(d) = self.drafts.get_mut(key)
            && d.ticket == Some(ticket)
        {
            if let Ok(r) = &mut result {
                d.names = std::mem::take(&mut r.names);
                if !d.same_selection() {
                    r.preview = None;
                }
            }
            d.ticket = None;
            d.result = Some(result);
        }
    }
}

impl Editor {
    pub fn delay(&self) -> Option<Duration> {
        self.due
            .map(|at| at.saturating_duration_since(Instant::now()))
    }
    pub fn ready(&self) -> bool {
        matches!(&self.result,Some(Ok(r)) if r.problems.is_empty())
    }
    pub fn rendering(&self) -> bool {
        self.ticket.is_some() && self.same_selection()
    }
    fn same_selection(&self) -> bool {
        self.query
            .as_ref()
            .and_then(|q| q.preview.as_ref())
            .is_some_and(|(role, merge)| role == &self.role && *merge == self.merge)
    }
    pub fn selection_changed(&mut self) {
        if !self.same_selection() {
            if let Some(q) = &mut self.query {
                q.preview = None;
            }
            if let Some(Ok(r)) = &mut self.result {
                r.preview = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::factory::recipe::default_recipe;
    #[test]
    fn only_the_latest_draft_and_repository_can_enable_save() {
        let mut e = Editors::default();
        let a = Scope::Setup("a");
        let mut r = default_recipe();
        let now = Instant::now();
        assert!(e.update(a, &r, false, now).is_none());
        assert!(e.update(a, &r, false, now + DELAY).is_some());
        r.guidance.push('x');
        assert!(e.update(a, &r, false, now + DELAY).is_none());
        e.settle("setup", 1, Ok(Default::default()));
        assert!(!e.get(a).ready());
        assert!(e.update(a, &r, false, now + DELAY * 2).is_some());
        e.settle("setup", 2, Ok(Default::default()));
        assert!(e.get(a).ready());
        let b = Scope::Setup("b");
        assert!(e.update(b, &r, false, now + DELAY * 3).is_none());
        assert!(!e.get(b).ready());
    }
    #[test]
    fn selecting_another_role_drops_in_flight_preview() {
        let mut e = Editors::default();
        let a = Scope::Template;
        e.get(a).role = "lead".into();
        assert!(
            e.update(a, &default_recipe(), true, Instant::now())
                .is_some()
        );
        assert!(e.get(a).rendering());
        e.get(a).role = "review".into();
        e.get(a).selection_changed();
        let result = PromptReport {
            preview: Some(Err("stale preview".into())),
            ..Default::default()
        };
        e.settle(a.key(), 1, Ok(Box::new(result)));
        assert!(
            e.get(a)
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .preview
                .is_none()
        );
        assert!(e.get(a).ready());
    }
}
