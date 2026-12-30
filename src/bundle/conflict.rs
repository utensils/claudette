//! Who already has the name of an imported bot or workflow.
//!
//! An imported item becomes an app item, and an app item is used instead of a
//! built-in or repository one of the same name. So those names count as taken
//! too. An import is for the whole app, so every repository's names do.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Serialize;

use crate::bots::{self, model::handle_key};
use crate::db::Database;
use crate::workflow::catalog::{self, WorkflowSource, id_key};

use super::BundleError;

/// Something that has an imported item's name already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum NameHolder {
    App,
    Builtin,
    /// An earlier item of the same bundle. This one is never saved over it.
    Bundle,
    /// The repository's display name.
    Repository {
        repository: String,
    },
}

/// The holders of each name in use, by the form names are compared in.
#[derive(Debug, Clone, Default)]
pub(super) struct Names(HashMap<String, Vec<NameHolder>>);

impl Names {
    pub(super) fn add(&mut self, key: String, holder: NameHolder) {
        let holders = self.0.entry(key).or_default();
        if !holders.contains(&holder) {
            holders.push(holder);
        }
    }

    pub(super) fn holders(&self, key: &str) -> Vec<NameHolder> {
        self.0.get(key).cloned().unwrap_or_default()
    }

    /// Every name in use.
    pub(super) fn keys(&self) -> HashSet<String> {
        self.0.keys().cloned().collect()
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct InUse {
    pub(super) bots: Names,
    pub(super) workflows: Names,
    /// What the bots and workflows of those names are shown as.
    pub(super) bot_names: Vec<String>,
    pub(super) workflow_titles: Vec<String>,
    /// The repositories whose names could not all be read, by display name.
    pub(super) unreadable: Vec<String>,
}

fn storage(e: impl std::fmt::Display) -> BundleError {
    BundleError::Storage(e.to_string())
}

impl InUse {
    /// Add the app's own bots and workflows.
    pub(super) fn add_app(&mut self, db: &Database) -> Result<(), BundleError> {
        for entry in bots::store::load(db).map_err(storage)? {
            self.bots.add(handle_key(&entry.handle), NameHolder::App);
            self.bot_names.extend(entry.bot.map(|bot| bot.name));
        }
        for listed in catalog::list(db, None).map_err(storage)?.workflows {
            if listed.source == WorkflowSource::App {
                self.workflows.add(id_key(&listed.id), NameHolder::App);
                let title = listed.definition.and_then(|d| d.title);
                self.workflow_titles.extend(title);
            }
        }
        Ok(())
    }
}

/// The names of the built-in bots and workflows, and of every repository's.
pub(super) fn names_outside_app(db: &Database) -> Result<InUse, BundleError> {
    let mut in_use = InUse::default();
    for bot in bots::builtin::builtin_bots() {
        let key = handle_key(&bot.handle);
        in_use.bots.add(key, NameHolder::Builtin);
        in_use.bot_names.push(bot.name);
    }
    for workflow in catalog::builtin_workflows() {
        let key = id_key(&workflow.id);
        in_use.workflows.add(key, NameHolder::Builtin);
        in_use.workflow_titles.extend(workflow.title);
    }
    for repo in db.list_repositories().map_err(storage)? {
        let path = Path::new(&repo.path);
        let holder = NameHolder::Repository {
            repository: repo.name.clone(),
        };
        let (bots, bots_read) = match crate::config::load_config(path) {
            Ok(config) => {
                let bots = config.unwrap_or_default().bots;
                (bots.entries, bots.problem.is_none())
            }
            Err(_) => (Vec::new(), false),
        };
        for entry in bots {
            in_use.bots.add(handle_key(&entry.handle), holder.clone());
            in_use.bot_names.extend(entry.bot.map(|bot| bot.name));
        }
        let (workflows, problem) = catalog::repository_workflow_names(path);
        for (id, title) in workflows {
            if !id.is_empty() {
                in_use.workflows.add(id_key(&id), holder.clone());
            }
            in_use.workflow_titles.extend(title);
        }
        if !bots_read || problem.is_some() {
            in_use.unreadable.push(repo.name);
        }
    }
    Ok(in_use)
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::bots::builtin::builtin_bots;
    use crate::workflow::catalog::builtin_workflows;

    /// A database with a repository "App" that has a bot and a workflow, both
    /// named `theirs`.
    fn db_with_repository() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let mut bot = builtin_bots().remove(0);
        bot.handle = "theirs".into();
        let config = serde_json::json!({ "bots": [bot] }).to_string();
        std::fs::write(dir.path().join(".claudette.json"), config).unwrap();
        let workflows = dir.path().join(catalog::REPO_WORKFLOWS_DIR);
        std::fs::create_dir_all(&workflows).unwrap();
        let mut workflow = builtin_workflows().remove(0);
        workflow.id = "theirs".into();
        let workflow = serde_json::to_string(&workflow).unwrap();
        std::fs::write(workflows.join("theirs.json"), workflow).unwrap();
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&crate::db::test_support::make_repo(
            "r1",
            dir.path().to_str().unwrap(),
            "App",
        ))
        .unwrap();
        (dir, db)
    }

    /// A built-in's name and the repository's, for a bot and a workflow each.
    fn bundle() -> String {
        let bot = builtin_bots().remove(0);
        let mut theirs = bot.clone();
        theirs.handle = "Theirs".into();
        let workflow = builtin_workflows().remove(0);
        let mut their_flow = workflow.clone();
        their_flow.id = "theirs".into();
        let bots = [bot, theirs];
        let workflows = [workflow, their_flow];
        serde_json::json!({ "bots": bots, "workflows": workflows }).to_string()
    }

    fn import(db: &Database, conflict_resolution: ConflictResolution) -> BundleImportResult {
        let options = BundleImportOptions {
            conflict_resolution,
            ..BundleImportOptions::default()
        };
        apply_import(db, &bundle(), &options, &|_| false).unwrap()
    }

    #[test]
    fn built_in_and_repository_names_are_conflicts() {
        let (_dir, db) = db_with_repository();
        let preview = preview_import(&db, &bundle()).unwrap();
        let repository = NameHolder::Repository {
            repository: "App".into(),
        };
        let expected = [vec![NameHolder::Builtin], vec![repository]];
        assert!(preview.bots.iter().all(|b| b.conflict));
        assert!(preview.workflows.iter().all(|w| w.conflict));
        let bots: Vec<_> = preview.bots.into_iter().map(|b| b.conflict_with).collect();
        let workflows = preview.workflows.into_iter().map(|w| w.conflict_with);
        assert_eq!(bots, expected);
        assert_eq!(workflows.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_repository_whose_names_cannot_be_read_is_named() {
        let (dir, db) = db_with_repository();
        let unreadable = || {
            let preview = preview_import(&db, &bundle()).unwrap();
            preview.unreadable_repositories
        };
        assert_eq!(unreadable(), [""; 0]);
        let config = dir.path().join(".claudette.json");
        for broken in ["{ not json", r#"{ "bots": 5 }"#] {
            std::fs::write(&config, broken).unwrap();
            assert_eq!(unreadable(), ["App"], "{broken}");
        }
        std::fs::remove_file(&config).unwrap();
        assert_eq!(unreadable(), [""; 0]);
        let workflows = dir.path().join(catalog::REPO_WORKFLOWS_DIR);
        std::fs::remove_dir_all(&workflows).unwrap();
        std::fs::write(&workflows, "").unwrap();
        assert_eq!(unreadable(), ["App"]);
    }

    /// The preview marks the second of two items with one name, and the
    /// import then saves both or skips the second.
    #[test]
    fn the_second_item_of_a_name_in_one_bundle_is_a_conflict() {
        let mut bot = builtin_bots().remove(0);
        bot.handle = "twin".into();
        let mut upper = bot.clone();
        upper.handle = "TWIN".into();
        let mut invalid = bot.clone();
        invalid.instructions = Default::default();
        let mut workflow = builtin_workflows().remove(0);
        workflow.id = "twin".into();
        let template = RecipeTemplate {
            name: "Twin".into(),
            recipe: crate::factory::recipe::default_recipe(),
        };
        let raw = serde_json::json!({
            "bots": [invalid, bot, upper],
            "workflows": [workflow, workflow],
            "recipe_templates": [template, template],
        })
        .to_string();
        let db = Database::open_in_memory().unwrap();
        let preview = preview_import(&db, &raw).unwrap();
        let second = vec![NameHolder::Bundle];
        // An invalid item is not saved, so it takes no name.
        let bots: Vec<_> = preview.bots.iter().map(|b| &b.conflict_with).collect();
        assert_eq!(bots, [&vec![], &vec![], &second]);
        let flows = preview.workflows.iter().map(|w| &w.conflict_with);
        assert_eq!(flows.collect::<Vec<_>>(), [&vec![], &second]);
        let templates = preview.recipe_templates.iter().map(|t| &t.conflict_with);
        assert_eq!(templates.collect::<Vec<_>>(), [&vec![], &second]);

        let import = |conflict_resolution| {
            let options = BundleImportOptions {
                conflict_resolution,
                change_default_recipe: Some(true),
                ..BundleImportOptions::default()
            };
            let db = Database::open_in_memory().unwrap();
            apply_import(&db, &raw, &options, &|_| false).unwrap()
        };
        let skipped = import(ConflictResolution::Skip);
        assert_eq!(skipped.imported_bots, ["twin"]);
        assert_eq!(skipped.skipped_workflows, ["twin"]);
        let both = import(ConflictResolution::Overwrite);
        assert_eq!(both.imported_bots, ["twin", "TWIN-imported"]);
        assert_eq!(both.imported_workflows, ["twin", "twin-imported"]);
    }

    #[test]
    fn a_bot_lists_the_workflows_of_its_bundle_that_name_it() {
        let mut bot = builtin_bots().remove(0);
        bot.handle = "Helper".into();
        let mut other = bot.clone();
        other.handle = "other".into();
        let mut workflow = serde_json::to_value(&builtin_workflows()[0]).unwrap();
        workflow["id"] = "uses-it".into();
        for step in workflow["steps"].as_object_mut().unwrap().values_mut() {
            if step["type"] == "agents" {
                step["use"] = serde_json::json!(["helper"]);
            }
        }
        let raw = serde_json::json!({ "bots": [bot, other], "workflows": [workflow] });
        let db = Database::open_in_memory().unwrap();
        let bots = preview_import(&db, &raw.to_string()).unwrap().bots;
        assert_eq!(bots[0].used_by, ["uses-it"]);
        assert_eq!(bots[1].used_by, [""; 0]);
    }

    /// A repository's own `implementer` is used instead of the built-in one,
    /// but not instead of one the app has: overwriting hides both.
    #[test]
    fn an_implementer_conflicts_with_the_built_in_and_the_repositorys() {
        use crate::bots::builtin::IMPLEMENTER;
        let (dir, db) = db_with_repository();
        let bots = builtin_bots();
        let bot = bots.iter().find(|b| b.handle == IMPLEMENTER).unwrap();
        let config = serde_json::json!({ "bots": [bot] }).to_string();
        std::fs::write(dir.path().join(".claudette.json"), &config).unwrap();
        let preview = preview_import(&db, &config).unwrap();
        let repository = NameHolder::Repository {
            repository: "App".into(),
        };
        assert_eq!(
            preview.bots[0].conflict_with,
            [NameHolder::Builtin, repository]
        );
        let used = || {
            let list = bots::effective::list(&db, Some("r1")).unwrap();
            list.find(IMPLEMENTER).unwrap().source
        };
        assert_eq!(used(), bots::BotSource::Repository);
        let options = BundleImportOptions {
            conflict_resolution: ConflictResolution::Overwrite,
            ..BundleImportOptions::default()
        };
        apply_import(&db, &config, &options, &|_| false).unwrap();
        assert_eq!(used(), bots::BotSource::App);
    }

    #[test]
    fn skip_and_rename_leave_built_in_and_repository_items_in_use() {
        let builtin_bot = &builtin_bots()[0].handle;
        let builtin_flow = &builtin_workflows()[0].id;
        let (_dir, db) = db_with_repository();
        let skipped = import(&db, ConflictResolution::Skip);
        assert_eq!(skipped.skipped_bots, [builtin_bot.as_str(), "Theirs"]);
        assert_eq!(skipped.skipped_workflows, [builtin_flow, "theirs"]);
        assert!(bots::store::load(&db).unwrap().is_empty());

        let renamed = import(&db, ConflictResolution::Rename);
        let as_imported = |name: &str| format!("{name}-imported");
        assert_eq!(
            renamed.imported_bots,
            [as_imported(builtin_bot), as_imported("Theirs")]
        );
        assert_eq!(
            renamed.imported_workflows,
            [as_imported(builtin_flow), as_imported("theirs")]
        );
    }

    #[test]
    fn overwrite_replaces_built_in_and_repository_items() {
        let (_dir, db) = db_with_repository();
        import(&db, ConflictResolution::Overwrite);
        let bots = bots::effective::list(&db, Some("r1")).unwrap();
        assert_eq!(bots.find("theirs").unwrap().source, bots::BotSource::App);
        let workflows = catalog::list(&db, Some("r1")).unwrap();
        let mine = workflows.find(&builtin_workflows()[0].id).unwrap();
        assert_eq!(mine.source, WorkflowSource::App);
    }
}
