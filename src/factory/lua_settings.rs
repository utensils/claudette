//! The `guidance` and `roles` a Lua workflow script returns.
//!
//! A factory runs on its recipe's guidance and roles, so a script's own count
//! only once they are in the recipe: [`attach`] puts them there, and
//! [`unused`] names those that are not.

use super::lua_workflow::{LuaWorkflowError, LuaWorkflowSummary, parse_lua_workflow};
use crate::model::Recipe;

/// Attach a script to `recipe`. The guidance and roles it returns replace the
/// recipe's. On an error the recipe is unchanged.
pub fn attach(recipe: &mut Recipe, source: &str) -> Result<(), LuaWorkflowError> {
    let summary = parse_lua_workflow(source)?;
    if let Some(guidance) = summary.guidance {
        recipe.guidance = guidance;
    }
    if let Some(own) = summary.recipe {
        recipe.roles = own.roles;
    }
    recipe.workflow_lua = Some(source.to_string());
    Ok(())
}

/// Attach a script to a recipe someone wrote out, whose own guidance and
/// roles win: the script's guidance fills in only a missing one. Returns what
/// the script sets that the recipe does not use.
pub fn attach_under(
    recipe: &mut Recipe,
    source: &str,
) -> Result<Vec<&'static str>, LuaWorkflowError> {
    let summary = parse_lua_workflow(source)?;
    if recipe.guidance.trim().is_empty()
        && let Some(guidance) = &summary.guidance
    {
        recipe.guidance = guidance.clone();
    }
    recipe.workflow_lua = Some(source.to_string());
    Ok(unused(&summary, recipe))
}

/// Which of `guidance` and `roles` the script sets to something other than
/// what `recipe` has, so that they do nothing.
pub fn unused(summary: &LuaWorkflowSummary, recipe: &Recipe) -> Vec<&'static str> {
    let guidance = summary.guidance.as_deref().unwrap_or_default().trim();
    let mut fields = Vec::new();
    if !guidance.is_empty() && guidance != recipe.guidance.trim() {
        fields.push("guidance");
    }
    if summary
        .recipe
        .as_ref()
        .is_some_and(|own| own.roles != recipe.roles)
    {
        fields.push("roles");
    }
    fields
}

/// [`unused`] for the script `recipe` carries. Empty when it has none, or one
/// that does not load, which `recipe::validate_recipe` reports.
pub fn unused_in(recipe: &Recipe) -> Vec<&'static str> {
    let source = recipe.workflow_lua.as_deref().unwrap_or_default();
    if source.trim().is_empty() {
        return Vec::new();
    }
    parse_lua_workflow(source).map_or_else(|_| Vec::new(), |summary| unused(&summary, recipe))
}

/// Why a script's `fields` are refused.
pub fn unused_message(fields: &[impl AsRef<str>]) -> String {
    let fields: Vec<&str> = fields.iter().map(AsRef::as_ref).collect();
    format!(
        "the Lua workflow sets {}, but the recipe's own differ and are the ones used; make them \
         the same or remove them from the script",
        fields.join(" and ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_config;
    use crate::factory::recipe::{default_recipe, recipe_for_new_factory};

    const GUIDED: &str = r#"return {
        guidance = "Be careful with auth.",
        select_worker = function() return nil end,
    }"#;
    const WITH_ROLES: &str = r#"return { roles = { lead = {}, implement = {} } }"#;

    #[test]
    fn a_repository_script_without_roles_still_gives_its_guidance() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".claudette")).unwrap();
        std::fs::write(dir.path().join(".claudette/workflow.lua"), GUIDED).unwrap();
        let config = load_config(dir.path()).unwrap();
        let recipe = recipe_for_new_factory(config.as_ref(), &[]);
        assert_eq!(recipe.guidance, "Be careful with auth.");
        assert_eq!(recipe.roles, default_recipe().roles);
        assert_eq!(unused_in(&recipe), [""; 0]);
    }

    #[test]
    fn a_written_out_recipe_wins_over_the_script_and_the_file_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let load = |guidance: &str, script: &str| {
            let mut recipe = default_recipe();
            recipe.guidance = guidance.into();
            let json = serde_json::json!({
                "factory": { "recipe": recipe, "workflow_lua": script }
            });
            std::fs::write(dir.path().join(".claudette.json"), json.to_string()).unwrap();
            load_config(dir.path()).unwrap().unwrap()
        };
        let guidance = |config: &crate::config::ClaudetteConfig| {
            let recipe = recipe_for_new_factory(Some(config), &[]);
            assert_eq!(recipe.roles, default_recipe().roles);
            recipe.guidance
        };
        let filled_in = load("", GUIDED);
        assert_eq!(guidance(&filled_in), "Be careful with auth.");
        assert_eq!(filled_in.warnings, [""; 0]);
        for (script, field) in [(GUIDED, "sets guidance,"), (WITH_ROLES, "sets roles,")] {
            let config = load("Mine", script);
            assert_eq!(guidance(&config), "Mine");
            assert_eq!(config.warnings.len(), 1);
            assert!(config.warnings[0].contains(field), "{:?}", config.warnings);
        }
    }

    #[test]
    fn unused_names_only_what_the_recipe_does_not_have() {
        let mut recipe = default_recipe();
        recipe.workflow_lua = Some(GUIDED.into());
        assert_eq!(unused_in(&recipe), ["guidance"]);
        recipe.workflow_lua = Some(WITH_ROLES.into());
        assert_eq!(unused_in(&recipe), ["roles"]);
        attach(&mut recipe, WITH_ROLES).unwrap();
        assert_eq!(recipe.roles.len(), 2);
        assert_eq!(unused_in(&recipe), [""; 0]);
    }
}
