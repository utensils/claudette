//! Routing input: the menu of roles a lead picks from. No selection logic
//! here; the lead decides and passes its `choice_reason` to
//! `runs::plan_run`, which records it on the run.

use serde::{Deserialize, Serialize};

use crate::model::{Recipe, RecipeAgent, RoleKind};

/// One role the lead can spawn a run for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleOption {
    pub id: String,
    pub kind: RoleKind,
    pub label: String,
    /// Who runs it. More than one means the role fans out.
    pub agents: Vec<RecipeAgent>,
    /// Tried in order when an agent is unavailable.
    pub fallback: Vec<RecipeAgent>,
    /// The owner's guidance on when to pick this role.
    pub use_when: String,
}

/// The recipe's roles as a menu, in recipe order. Lead roles are left out:
/// the lead does not spawn another lead.
pub fn list_role_options(recipe: &Recipe) -> Vec<RoleOption> {
    recipe
        .roles
        .iter()
        .filter(|r| r.kind != RoleKind::Lead)
        .map(|r| RoleOption {
            id: r.id.clone(),
            kind: r.kind,
            label: r.label.clone(),
            agents: r.agents.clone(),
            fallback: r.fallback.clone(),
            use_when: r.use_when.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RecipeRole;

    #[test]
    fn options_carry_each_non_lead_role_in_recipe_order() {
        let agent = |b: &str| RecipeAgent {
            backend_id: Some(b.into()),
            ..Default::default()
        };
        let recipe = Recipe {
            roles: vec![
                RecipeRole {
                    id: "lead".into(),
                    kind: RoleKind::Lead,
                    ..Default::default()
                },
                RecipeRole {
                    id: "risky".into(),
                    kind: RoleKind::Implement,
                    label: "Risky worker".into(),
                    agents: vec![agent("anthropic")],
                    fallback: vec![agent("codex")],
                    use_when: "lifecycle or locks".into(),
                    permission: "full".into(),
                    ..Default::default()
                },
                RecipeRole {
                    id: "review".into(),
                    kind: RoleKind::Review,
                    agents: vec![agent("codex"), agent("antigravity")],
                    ..Default::default()
                },
            ],
            guidance: "g".into(),
            ..Recipe::default()
        };
        let options = list_role_options(&recipe);
        assert_eq!(
            options,
            vec![
                RoleOption {
                    id: "risky".into(),
                    kind: RoleKind::Implement,
                    label: "Risky worker".into(),
                    agents: vec![agent("anthropic")],
                    fallback: vec![agent("codex")],
                    use_when: "lifecycle or locks".into(),
                },
                RoleOption {
                    id: "review".into(),
                    kind: RoleKind::Review,
                    label: String::new(),
                    agents: vec![agent("codex"), agent("antigravity")],
                    fallback: vec![],
                    use_when: String::new(),
                },
            ]
        );
    }
}
