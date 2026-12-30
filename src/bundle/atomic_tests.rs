//! An import saves everything or nothing.

use super::*;
use crate::factory::recipe::default_recipe;

const SETTINGS: [&str; 3] = [
    bots::store::APP_BOTS_SETTING_KEY,
    workflow_catalog::APP_WORKFLOWS_SETTING_KEY,
    crate::factory::recipe::RECIPE_TEMPLATES_SETTING_KEY,
];

/// One new bot, workflow and template.
fn bundle() -> String {
    let mut bot = bots::builtin::builtin_bots().remove(0);
    bot.handle = "new".into();
    let mut workflow = workflow_catalog::builtin_workflows().remove(0);
    workflow.id = "new".into();
    let template = RecipeTemplate {
        name: "New".into(),
        recipe: default_recipe(),
    };
    serde_json::json!({
        "bots": [bot], "workflows": [workflow], "recipe_templates": [template],
    })
    .to_string()
}

fn options() -> BundleImportOptions {
    BundleImportOptions {
        change_default_recipe: Some(true),
        ..BundleImportOptions::default()
    }
}

fn stored(db: &Database) -> Vec<Option<String>> {
    SETTINGS
        .iter()
        .map(|key| db.get_app_setting(key).unwrap())
        .collect()
}

/// An item that cannot be read is skipped by name; the others are still saved
/// all together or not at all.
#[test]
fn an_unreadable_item_does_not_stop_or_split_an_import() {
    let db = Database::open_in_memory().unwrap();
    let mut raw: Value = serde_json::from_str(&bundle()).unwrap();
    raw["workflows"].as_array_mut().unwrap().insert(
        0,
        serde_json::json!({ "version": 1, "id": "new", "steps": 1 }),
    );
    let raw = raw.to_string();
    db.execute_batch(&format!(
        "CREATE TRIGGER refuse BEFORE INSERT ON app_settings
         WHEN NEW.key = '{}' BEGIN SELECT RAISE(ABORT, 'disk trouble'); END;",
        SETTINGS[2]
    ))
    .unwrap();
    apply_import(&db, &raw, &options(), &|_| false).unwrap_err();
    assert_eq!(stored(&db), [None, None, None]);

    db.execute_batch("DROP TRIGGER refuse").unwrap();
    // It is not saved, so its name is still free for the readable one.
    let preview = preview_import(&db, &raw).unwrap();
    assert_eq!(preview.unreadable.len(), 1);
    assert!(!preview.workflows[0].conflict);
    let result = apply_import(&db, &raw, &options(), &|_| false).unwrap();
    assert_eq!(result.imported_bots, ["new"]);
    assert_eq!(result.imported_workflows, ["new"]);
    assert_eq!(result.skipped_workflows, ["new"]);
    assert_eq!(result.warnings.len(), 1);
}

#[test]
fn a_write_that_fails_undoes_the_ones_before_it() {
    let db = Database::open_in_memory().unwrap();
    let options = options();
    db.execute_batch(&format!(
        "CREATE TRIGGER refuse BEFORE INSERT ON app_settings
         WHEN NEW.key = '{}' BEGIN SELECT RAISE(ABORT, 'disk trouble'); END;",
        SETTINGS[2]
    ))
    .unwrap();
    let failed = apply_import(&db, &bundle(), &options, &|_| false).unwrap_err();
    assert!(failed.to_string().contains("disk trouble"), "{failed}");
    assert_eq!(stored(&db), [None, None, None]);

    db.execute_batch("DROP TRIGGER refuse").unwrap();
    let result = apply_import(&db, &bundle(), &options, &|_| false).unwrap();
    assert_eq!(result.imported_bots, ["new"]);
    assert!(stored(&db).iter().all(Option::is_some));
}

/// Imports and other saves at once: each save reads what the others wrote.
#[test]
fn imports_and_other_saves_at_once_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    Database::open(&path).unwrap();
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for i in 0..4 {
            let (path, barrier) = (&path, &barrier);
            scope.spawn(move || {
                let db = Database::open(path).unwrap();
                barrier.wait();
                if i % 2 == 0 {
                    let options = options();
                    apply_import(&db, &bundle(), &options, &|_| false).unwrap();
                } else {
                    let name = format!("Mine {i}");
                    templates::save_template(&db, &name, default_recipe()).unwrap();
                }
            });
        }
    });
    let db = Database::open(&path).unwrap();
    assert_eq!(bots::store::load(&db).unwrap().len(), 2);
    assert_eq!(load_recipe_templates(&db).unwrap().len(), 4);
}

/// Saving a template reads the list and writes it back under this lock, with
/// no transaction, so an import must not write in between.
#[test]
fn an_import_waits_for_a_template_being_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    Database::open(&path).unwrap();
    let saving = templates::lock();
    let (done, imported) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let path = &path;
        // Moving `done` in ends the wait below if this fails.
        scope.spawn(move || {
            let db = Database::open(path).unwrap();
            apply_import(&db, &bundle(), &options(), &|_| false).unwrap();
            done.send(()).unwrap();
        });
        let early = imported.recv_timeout(std::time::Duration::from_millis(300));
        assert!(early.is_err(), "imported while a template was being saved");
        drop(saving);
        imported.recv().unwrap();
    });
}
