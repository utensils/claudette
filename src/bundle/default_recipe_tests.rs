//! The recipe new factories start from changes only when the caller allows it.

use super::*;
use crate::factory::recipe::{default_recipe, recipe_for_new_factory};

fn template(name: &str, guidance: &str) -> RecipeTemplate {
    let mut recipe = default_recipe();
    recipe.guidance = guidance.into();
    RecipeTemplate {
        name: name.into(),
        recipe,
    }
}

/// Import "Team" and "Other" over `saved` and return the recipe of a new
/// factory, the saved names, and what the preview said about "Team".
fn import(
    saved: &[RecipeTemplate],
    change_default_recipe: bool,
) -> (Recipe, Vec<String>, Option<DefaultRecipeChange>) {
    let db = Database::open_in_memory().unwrap();
    save_recipe_templates(&db, saved).unwrap();
    let new = [template("Team", "theirs"), template("Other", "theirs")];
    let raw = serde_json::json!({ "recipe_templates": new }).to_string();
    let preview = preview_import(&db, &raw).unwrap().recipe_templates;
    assert_eq!(preview[1].default_change, None);
    let options = BundleImportOptions {
        conflict_resolution: ConflictResolution::Overwrite,
        change_default_recipe,
        ..BundleImportOptions::default()
    };
    apply_import(&db, &raw, &options, &|_| false).unwrap();
    let now = load_recipe_templates(&db).unwrap();
    let names = now.iter().map(|t| t.name.clone()).collect();
    let recipe = recipe_for_new_factory(None, &now);
    (recipe, names, preview[0].default_change)
}

#[test]
fn the_first_template_becomes_the_default_only_when_allowed() {
    let becomes = Some(DefaultRecipeChange::BecomesDefault);
    let (recipe, names, change) = import(&[], false);
    assert_eq!(
        (recipe, names, change),
        (default_recipe(), Vec::new(), becomes)
    );
    let (recipe, names, _) = import(&[], true);
    assert_eq!(recipe.guidance, "theirs");
    assert_eq!(names, ["Team", "Other"]);
}

#[test]
fn the_default_template_is_overwritten_only_when_allowed() {
    let saved = [template("team", "mine"), template("other", "mine")];
    let (recipe, names, change) = import(&saved, false);
    assert_eq!(recipe.guidance, "mine");
    assert_eq!(names, ["team", "Other", "Team (imported)"]);
    assert_eq!(change, Some(DefaultRecipeChange::ReplacesDefault));
    let (recipe, names, _) = import(&saved, true);
    assert_eq!(recipe.guidance, "theirs");
    assert_eq!(names, ["Team", "Other"]);
}
