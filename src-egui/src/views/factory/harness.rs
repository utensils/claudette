//! The agent backends and models the recipe editor knows: one reviewer per
//! agent harness and the names
//! "Describe it" recognises. Published once per frame into context memory,
//! so the editor's pure widgets need no `AppState`.

use std::sync::Arc;

use claudette::agent_backend::{AgentBackendConfig, AgentBackendRuntimeHarness as Harness};
use claudette::factory::review_loop::{CatalogBackend, DescribeCatalog};
use claudette::model::{RecipeAgent, RecipeRole};
use egui::{Id, Ui};

use crate::backend::agent_runtime::BackendGates;
use crate::i18n::{t as tr, tf, try_t};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::ui::primitives::text;
use crate::views::chat::model_picker::{self, PickerModel};

use super::para;

const NS: &str = "factoryRecipe";

/// The backend and model two reviewers must differ in.
type Read = (String, Option<String>);

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    backend: String,
    /// The backend's name.
    label: String,
    model: String,
    legacy: bool,
    harness: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct Registry {
    models: Vec<Entry>,
    default_backend: String,
}

fn harness_key(h: Harness) -> &'static str {
    match h {
        Harness::ClaudeCode => "claude_code",
        Harness::CodexAppServer => "codex_app_server",
        Harness::AntigravityAcp => "antigravity_acp",
        Harness::Acp => "acp",
    }
}

impl Registry {
    fn build(
        models: Vec<PickerModel>,
        backends: &[AgentBackendConfig],
        default_backend: Option<&str>,
    ) -> Self {
        let models = models
            .into_iter()
            .map(|m| {
                let backend = m.backend_id.unwrap_or_else(|| "anthropic".into());
                let config = backends
                    .iter()
                    .find(|b| b.id == backend)
                    .filter(|_| backend != "anthropic");
                Entry {
                    label: config.map_or(m.group, |b| b.label.clone()),
                    harness: config.map_or("claude_code", |b| harness_key(b.effective_harness())),
                    model: m.id,
                    legacy: m.legacy,
                    backend,
                }
            })
            .collect();
        Self {
            models,
            default_backend: default_backend.unwrap_or("anthropic").to_owned(),
        }
    }

    pub fn catalog(&self) -> DescribeCatalog {
        let mut backends: Vec<CatalogBackend> = Vec::new();
        for m in &self.models {
            if !backends.iter().any(|b| b.id == m.backend) {
                backends.push(CatalogBackend {
                    id: m.backend.clone(),
                    label: m.label.clone(),
                });
            }
        }
        DescribeCatalog { backends }
    }

    fn backend_of<'a>(&'a self, a: &'a RecipeAgent) -> &'a str {
        match (&a.backend_id, &a.model) {
            (Some(b), _) => b,
            (None, Some(_)) => "anthropic",
            (None, None) => &self.default_backend,
        }
    }

    /// `None`: the registry doesn't list the agent's backend.
    fn harness_of(&self, a: &RecipeAgent) -> Option<&'static str> {
        let backend = self.backend_of(a);
        self.models
            .iter()
            .find(|m| m.backend == backend)
            .map(|m| m.harness)
    }

    /// One entry per harness: the first model listed for it outside "More".
    fn choices(&self) -> Vec<&Entry> {
        let mut out: Vec<&Entry> = Vec::new();
        for m in &self.models {
            match out.iter_mut().find(|c| c.harness == m.harness) {
                None => out.push(m),
                Some(have) if have.legacy && !m.legacy => *have = m,
                Some(_) => {}
            }
        }
        out
    }

    /// The role after "Add a reviewer for each agent harness", or why there
    /// is nothing to do (`(locale key, harness)`).
    fn per_harness(&self, role: &RecipeRole) -> Result<RecipeRole, (&'static str, &'static str)> {
        let choices = self.choices();
        if choices.len() < 2 {
            let only = choices.first().map_or("unknown", |c| c.harness);
            return Err(("panel.blocked_one_harness", only));
        }
        let covered: Vec<_> = role.agents.iter().map(|a| self.harness_of(a)).collect();
        let mut next = role.clone();
        for c in choices {
            if !covered.contains(&Some(c.harness)) {
                next.agents.push(RecipeAgent {
                    backend_id: Some(c.backend.clone()),
                    model: Some(c.model.clone()),
                    ..Default::default()
                });
            }
        }
        if next.merge.is_none() && next.agents.len() > 1 {
            next.merge = Some(Default::default());
        }
        if next == *role {
            return Err(("panel.blocked_all_covered", "unknown"));
        }
        Ok(next)
    }

    /// Reviewers, distinct harnesses (unknown ones count as one) and the
    /// groups of 1-based reviewers on the same backend and model.
    fn state(&self, role: &RecipeRole) -> (usize, usize, Vec<Vec<usize>>) {
        let mut harnesses: Vec<_> = role.agents.iter().map(|a| self.harness_of(a)).collect();
        harnesses.sort_unstable();
        harnesses.dedup();
        let key = |a: &RecipeAgent| match (&a.backend_id, &a.model) {
            (None, None) => None,
            _ => Some((self.backend_of(a).to_owned(), a.model.clone())),
        };
        let mut groups: Vec<(Option<Read>, Vec<usize>)> = Vec::new();
        for (i, a) in role.agents.iter().enumerate() {
            let k = key(a);
            match groups.iter_mut().find(|g| g.0 == k) {
                Some(g) => g.1.push(i + 1),
                None => groups.push((k, vec![i + 1])),
            }
        }
        let same = groups.into_iter().map(|g| g.1).filter(|g| g.len() > 1);
        (role.agents.len(), harnesses.len(), same.collect())
    }

    fn agent_name(&self, a: &RecipeAgent) -> String {
        if a.backend_id.is_none() && a.model.is_none() {
            return tr(NS, "agent.app_default").to_owned();
        }
        let backend = self.backend_of(a);
        let label = self
            .models
            .iter()
            .find(|m| m.backend == backend)
            .map_or(backend, |m| &m.label);
        match &a.model {
            Some(model) => format!("{label} · {model}"),
            None => label.to_owned(),
        }
    }
}

fn harness_name(key: &str) -> String {
    try_t(NS, &format!("harness.{key}")).map_or_else(|| key.to_owned(), str::to_owned)
}

fn slot() -> Id {
    Id::unique("factory-harness-registry")
}

pub fn publish(ctx: &egui::Context, s: &AppState) {
    let gates = BackendGates::from_settings(|k| s.settings.get(k).cloned());
    let backends = s.settings_ui.agents.models.backends(&s.agents.backends);
    let registry = Registry::build(
        model_picker::registry(backends, Some(gates)),
        backends,
        s.settings.get("default_agent_backend").map(String::as_str),
    );
    ctx.data_mut(|d| d.insert_temp(slot(), Arc::new(registry)));
}

pub fn registry(ui: &Ui) -> Arc<Registry> {
    ui.data(|d| d.get_temp(slot())).unwrap_or_default()
}

/// Under a reviewer's row.
pub fn runs_on(ui: &mut Ui, t: &ThemeTokens, a: &RecipeAgent) {
    let name = harness_name(registry(ui).harness_of(a).unwrap_or("unknown"));
    let line = tf(NS, "agent.harness", &[("harness", &name)]);
    para(ui, line, Type::Caption, t.c.text_dim);
}

/// The one-step action and the panel's summary, under a review role's agents.
pub fn panel(ui: &mut Ui, t: &ThemeTokens, role: &mut RecipeRole) {
    let registry = registry(ui);
    let plan = registry.per_harness(role);
    ui.add_space(4.);
    // Wraps: the label is wider than a narrow pane.
    let each = text(tr(NS, "panel.add_each"), Type::Caption, t.c.text_primary);
    let add = ui
        .add_enabled(plan.is_ok(), egui::Button::new(each).wrap())
        .clicked();
    let hint = match &plan {
        Err((key, harness)) => tf(NS, key, &[("harness", &harness_name(harness))]),
        Ok(_) => tr(NS, "panel.add_each_hint").to_owned(),
    };
    para(ui, hint, Type::Caption, t.c.text_muted);
    let (reviewers, harnesses, same) = registry.state(role);
    if reviewers > 0 {
        let reviewers_text = tf("factory", "panel.reviewers", &[("count", &reviewers)]);
        let harnesses_text = tf("factory", "panel.harnesses", &[("count", &harnesses)]);
        let merge = role
            .merge
            .as_ref()
            .map(|m| registry.agent_name(&m.agent))
            .unwrap_or_default();
        let key = match &role.merge {
            _ if reviewers < 2 => "panel.state_single",
            Some(_) => "panel.state",
            None => "panel.state_no_merge",
        };
        let line = tf(
            NS,
            key,
            &[
                ("reviewers", &reviewers_text),
                ("harnesses", &harnesses_text),
                ("merge", &merge),
            ],
        );
        para(ui, line, Type::Caption, t.c.text_primary);
    }
    for group in same {
        let list = group
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let line = tf(NS, "panel.same_read", &[("reviewers", &list)]);
        para(ui, line, Type::Caption, t.c.text_muted);
    }
    if add && let Ok(next) = plan {
        *role = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(backend: &str, model: &str, harness: &'static str, legacy: bool) -> Entry {
        Entry {
            backend: backend.into(),
            label: backend.to_uppercase(),
            model: model.into(),
            legacy,
            harness,
        }
    }

    #[test]
    fn one_reviewer_is_added_per_missing_harness_with_a_merge_step() {
        let registry = Registry {
            models: vec![
                entry("anthropic", "opus", "claude_code", false),
                entry("codex", "old", "codex_app_server", true),
                entry("codex", "new", "codex_app_server", false),
                entry("ollama", "llama", "claude_code", false),
            ],
            default_backend: "anthropic".into(),
        };
        let role = RecipeRole {
            agents: vec![RecipeAgent::default()],
            ..Default::default()
        };
        let next = registry.per_harness(&role).expect("something to add");
        assert_eq!(next.agents.len(), 2);
        assert_eq!(next.agents[1].model.as_deref(), Some("new"));
        assert!(next.merge.is_some());
        assert_eq!(registry.state(&next), (2, 2, vec![]));
        assert_eq!(
            registry.per_harness(&next),
            Err(("panel.blocked_all_covered", "unknown"))
        );
        let ids: Vec<_> = registry
            .catalog()
            .backends
            .into_iter()
            .map(|b| b.id)
            .collect();
        assert_eq!(ids, ["anthropic", "codex", "ollama"]);
    }
}
