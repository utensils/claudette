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
        change_default_recipe: Some(change_default_recipe),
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

/// Without an answer nothing is saved, items that change no default included.
#[test]
fn an_import_that_would_change_the_default_is_refused_without_an_answer() {
    let db = Database::open_in_memory().unwrap();
    let bot = &bots::builtin::builtin_bots()[0];
    let bundle = |guidance: &str| {
        serde_json::json!({
            "bots": [bot], "recipe_templates": [template("Team", guidance)],
        })
        .to_string()
    };
    let import = |raw: &str, conflict_resolution, change_default_recipe| {
        let options = BundleImportOptions {
            conflict_resolution,
            change_default_recipe,
            ..BundleImportOptions::default()
        };
        apply_import(&db, raw, &options, &|_| false)
    };
    let (rename, overwrite) = (ConflictResolution::Rename, ConflictResolution::Overwrite);

    let refused = import(&bundle("first"), rename, None).unwrap_err();
    assert_eq!(refused.code(), "bundle_invalid");
    assert!(bots::store::load(&db).unwrap().is_empty());
    assert!(load_recipe_templates(&db).unwrap().is_empty());

    import(&bundle("first"), rename, Some(true)).unwrap();
    let bots = bots::store::load(&db).unwrap().len();
    let refused = import(&bundle("second"), overwrite, None).unwrap_err();
    assert_eq!(refused.code(), "bundle_invalid");
    let saved = load_recipe_templates(&db).unwrap();
    assert_eq!(saved[0].recipe.guidance, "first");
    assert_eq!(bots::store::load(&db).unwrap().len(), bots);

    // A renamed copy changes no default, so there is nothing to answer.
    let renamed = import(&bundle("second"), rename, None).unwrap();
    assert_eq!(renamed.imported_recipe_templates, ["Team (imported)"]);
}

/// A template that will not be imported changes no default either.
#[test]
fn a_template_with_too_long_a_name_is_reported_and_skipped() {
    let db = Database::open_in_memory().unwrap();
    let name = "x".repeat(templates::MAX_TEMPLATE_NAME_CHARS + 1);
    let raw = serde_json::json!({ "recipe_templates": [template(&name, "")] }).to_string();
    let preview = preview_import(&db, &raw).unwrap();
    assert!(preview.has_errors);
    assert_eq!(preview.recipe_templates[0].issues.len(), 1);
    assert_eq!(preview.recipe_templates[0].default_change, None);
    let result = apply_import(&db, &raw, &BundleImportOptions::default(), &|_| false).unwrap();
    assert_eq!(result.skipped_recipe_templates, [name]);
}
