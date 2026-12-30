//! What a renamed bot or workflow is called, and that the preview says so.

use super::*;
use crate::bots::builtin::builtin_bots;
use crate::workflow::catalog::{builtin_workflows, validate_definition};
use crate::workflow::text::MAX_TITLE_CHARS;

fn flow(id: &str, title: Option<&str>) -> WorkflowDefinition {
    let mut workflow = builtin_workflows().remove(0);
    workflow.id = id.into();
    workflow.title = title.map(str::to_string);
    workflow
}

fn bot(handle: &str, name: &str) -> Bot {
    let mut bot = builtin_bots().remove(0);
    bot.handle = handle.into();
    bot.name = name.into();
    bot
}

fn bundle(bots: &[Bot], workflows: &[WorkflowDefinition]) -> String {
    serde_json::json!({ "bots": bots, "workflows": workflows }).to_string()
}

fn import(db: &Database, raw: &str, conflict_resolution: ConflictResolution) {
    let options = BundleImportOptions {
        conflict_resolution,
        ..BundleImportOptions::default()
    };
    apply_import(db, raw, &options, &|_| false).unwrap();
}

/// The app's workflows as (id, title).
fn workflows(db: &Database) -> Vec<(String, Option<String>)> {
    let listed = workflow_catalog::list(db, None).unwrap().workflows;
    let app = listed
        .into_iter()
        .filter(|w| w.source == workflow_catalog::WorkflowSource::App);
    app.map(|w| (w.id, w.definition.and_then(|d| d.title)))
        .collect()
}

/// The app's bots as (handle, name).
fn saved_bots(db: &Database) -> Vec<(String, String)> {
    let entries = bots::store::load(db).unwrap().into_iter();
    entries.map(|e| (e.handle, e.bot.unwrap().name)).collect()
}

fn pair(id: &str, title: &str) -> (String, Option<String>) {
    (id.into(), Some(title.into()))
}

#[test]
fn each_renamed_copy_gets_a_title_of_its_own() {
    let db = Database::open_in_memory().unwrap();
    let raw = bundle(
        &[],
        &[flow("ship", Some("Ship it")), flow("ship", Some("Ship it"))],
    );
    import(&db, &raw, ConflictResolution::Rename);
    import(&db, &raw, ConflictResolution::Rename);
    assert_eq!(
        workflows(&db),
        [
            pair("ship", "Ship it"),
            pair("ship-imported", "Ship it (imported)"),
            pair("ship-imported-2", "Ship it (imported 2)"),
            pair("ship-imported-3", "Ship it (imported 3)"),
        ]
    );
}

#[test]
fn a_workflow_without_a_title_is_given_none() {
    let db = Database::open_in_memory().unwrap();
    let raw = bundle(&[], &[flow("ship", None)]);
    import(&db, &raw, ConflictResolution::Rename);
    import(&db, &raw, ConflictResolution::Rename);
    let saved = [("ship".into(), None), ("ship-imported".into(), None)];
    assert_eq!(workflows(&db), saved);
}

#[test]
fn an_item_that_keeps_its_id_keeps_its_title() {
    let db = Database::open_in_memory().unwrap();
    // The title of a built-in, under an id nothing has.
    let title = builtin_workflows()[0].title.clone().unwrap();
    let raw = bundle(&[bot("mine", "Mine")], &[flow("mine", Some(&title))]);
    for policy in [
        ConflictResolution::Rename,
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
    ] {
        import(&db, &raw, ConflictResolution::Overwrite);
        if policy != ConflictResolution::Rename {
            import(&db, &raw, policy);
        }
        assert_eq!(workflows(&db), [pair("mine", &title)], "{policy:?}");
        assert_eq!(saved_bots(&db), [("mine".into(), "Mine".into())]);
    }
}

#[test]
fn a_copy_avoids_the_titles_of_built_ins_repositories_and_later_items() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(workflow_catalog::REPO_WORKFLOWS_DIR);
    std::fs::create_dir_all(&folder).unwrap();
    let theirs = flow("theirs", Some("  ship IT (imported) "));
    let theirs = serde_json::to_string(&theirs).unwrap();
    std::fs::write(folder.join("theirs.json"), theirs).unwrap();
    let db = Database::open_in_memory().unwrap();
    let path = dir.path().to_str().unwrap();
    db.insert_repository(&crate::db::test_support::make_repo("r1", path, "App"))
        .unwrap();
    let mine = flow(&builtin_workflows()[0].id, Some("Ship it"));
    let later = flow("later", Some("Ship it (imported 2)"));
    import(
        &db,
        &bundle(&[], &[mine, later]),
        ConflictResolution::Rename,
    );
    let titles: Vec<_> = workflows(&db).into_iter().map(|w| w.1.unwrap()).collect();
    assert_eq!(titles, ["Ship it (imported 3)", "Ship it (imported 2)"]);
}

#[test]
fn a_long_title_is_cut_between_characters_to_fit() {
    let db = Database::open_in_memory().unwrap();
    let title = "\u{e9}".repeat(MAX_TITLE_CHARS);
    let raw = bundle(&[], &[flow("long", Some(&title))]);
    for _ in 0..3 {
        import(&db, &raw, ConflictResolution::Rename);
    }
    let saved = workflows(&db);
    let cut = |suffix: &str| "\u{e9}".repeat(MAX_TITLE_CHARS - suffix.len()) + suffix;
    assert_eq!(saved[1].1, Some(cut(" (imported)")));
    assert_eq!(saved[2].1, Some(cut(" (imported 2)")));
    for (id, title) in saved {
        assert!(validate_definition(&flow(&id, title.as_deref())).is_empty());
    }
}

#[test]
fn renamed_bots_get_names_of_their_own() {
    let db = Database::open_in_memory().unwrap();
    let raw = bundle(&[bot("helper", "Helper"), bot("bare", "")], &[]);
    for _ in 0..3 {
        import(&db, &raw, ConflictResolution::Rename);
    }
    let names: Vec<_> = saved_bots(&db).into_iter().map(|b| b.1).collect();
    let expected = [
        "Helper",
        "",
        "Helper (imported)",
        "",
        "Helper (imported 2)",
        "",
    ];
    assert_eq!(names, expected);
}

#[test]
fn the_preview_says_what_each_policy_saves() {
    let mine = [flow("ship", Some("Ship it")), flow("other", Some("Other"))];
    let raw = bundle(
        &[bot("helper", "Helper"), bot("helper", "Helper")],
        &[mine[0].clone(), mine[0].clone(), mine[1].clone()],
    );
    for policy in [ConflictResolution::Rename, ConflictResolution::Overwrite] {
        let db = Database::open_in_memory().unwrap();
        let first = bundle(&[bot("helper", "Helper")], &mine[..1]);
        import(&db, &first, ConflictResolution::Rename);
        let preview = preview_import(&db, &raw).unwrap();
        let pick = |renames: Renames| match policy {
            ConflictResolution::Overwrite => renames.overwrite,
            _ => renames.rename,
        };
        let promised_flows: Vec<_> = preview
            .workflows
            .into_iter()
            .map(|w| match pick(w.saved_as) {
                Some(saved) => (saved.id, saved.title),
                None => (w.id, w.definition.title),
            })
            .collect();
        let promised_bots: Vec<_> = preview
            .bots
            .into_iter()
            .map(|b| match pick(b.saved_as) {
                Some(saved) => (saved.id, saved.title.unwrap()),
                None => (b.handle, b.name),
            })
            .collect();
        import(&db, &raw, policy);
        let flows = workflows(&db);
        assert!(
            promised_flows.iter().all(|w| flows.contains(w)),
            "{policy:?}: {promised_flows:?} {flows:?}"
        );
        let bots = saved_bots(&db);
        assert!(
            promised_bots.iter().all(|b| bots.contains(b)),
            "{policy:?}: {promised_bots:?} {bots:?}"
        );
        // The first of two keeps the id only by overwriting what has it.
        let kept = policy == ConflictResolution::Overwrite;
        assert_eq!(promised_flows[0].0 == "ship", kept);
        assert_ne!(promised_flows[1], promised_flows[0]);
    }
}

#[test]
fn the_step_count_leaves_out_the_end_steps() {
    let db = Database::open_in_memory().unwrap();
    let workflow = flow("count", None);
    let ends = workflow
        .steps
        .values()
        .filter(|step| matches!(step, Step::End(_)))
        .count();
    assert!(ends > 0);
    let steps = workflow.steps.len() - ends;
    let preview = preview_import(&db, &bundle(&[], &[workflow])).unwrap();
    assert_eq!(preview.workflows[0].step_count, steps);
}
