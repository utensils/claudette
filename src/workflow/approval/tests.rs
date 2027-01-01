use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;
use crate::bundle;
use crate::workflow::catalog::owner::{StartedFrom, create_typed, save_typed};
use crate::workflow::catalog::{Expected, create, delete, put_in_tx, save};
use crate::workflow::check_commands::COMMAND_KEY_PREFIX;

/// A workflow that runs `run` without asking, and then deploys once asked.
fn workflow(id: &str, run: &[&str]) -> Definition {
    serde_json::from_value(json!({
        "version": 1, "id": id, "title": "Mine", "start": "check",
        "steps": {
            "check": {
                "type": "command", "stage": "in_flight", "run": run,
                "needs_approval": false, "on": { "passed": "ask", "failed": "done" }
            },
            "ask": {
                "type": "gate", "stage": "awaiting_approval",
                "on": { "approve": "deploy", "stop": "done" }
            },
            "deploy": {
                "type": "command", "stage": "awaiting_approval", "run": ["make", "deploy"],
                "on": { "passed": "done", "failed": "done" }
            },
            "done": { "type": "end", "stage": "done" }
        }
    }))
    .unwrap()
}

fn mine() -> Definition {
    workflow("mine", &["make", "check"])
}

fn db() -> Database {
    Database::open_in_memory().unwrap()
}

fn status(db: &Database, id: &str) -> ApprovalStatus {
    shown(db, WorkflowSource::App, None, id).unwrap().status
}

fn stored(db: &Database, id: &str) -> catalog::ListedWorkflow {
    catalog::get_from(db, None, WorkflowSource::App, id).unwrap()
}

fn revision(db: &Database, id: &str) -> String {
    stored(db, id).revision.unwrap()
}

/// An edit in the editor of the version stored now.
fn edit(db: &Database, id: &str, def: &Definition) {
    save_typed(db, id, Expected::Revision(&revision(db, id)), def).unwrap();
}

fn copy_of(db: &Database, source: WorkflowSource, id: &str) -> StartedFrom {
    let listed = catalog::get_from(db, None, source, id).unwrap();
    StartedFrom::Copy {
        source,
        id: id.into(),
        shown_revision: listed.shown_revision,
    }
}

// ----- each way in -----

#[test]
fn a_new_workflow_typed_in_the_editor_is_approved() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    assert_eq!(status(&db, "MINE"), ApprovalStatus::Approved);
}

#[test]
fn an_edit_of_an_approved_workflow_is_approved() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    edit(&db, "mine", &workflow("mine", &["bun", "test"]));
    assert_eq!(status(&db, "mine"), ApprovalStatus::Approved);
    // Also under a new id, which takes the approval away from the old one.
    edit(&db, "mine", &workflow("other", &["bun", "lint"]));
    assert_eq!(status(&db, "other"), ApprovalStatus::Approved);
    create(&db, workflow("mine", &["bun", "test"])).unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);
}

/// Nobody approved the commands that were there, so typing beside them, or
/// only a title, must not.
#[test]
fn an_edit_of_an_unapproved_workflow_does_not_approve_it() {
    let db = db();
    create(&db, mine()).unwrap();
    let mut titled = mine();
    titled.title = Some("Looked at".into());
    edit(&db, "mine", &titled);
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);
    edit(&db, "mine", &workflow("mine", &["bun", "test"]));
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);
}

/// The edit began from a version that may be gone, so its commands can be
/// anyone's.
#[test]
fn saving_over_a_version_that_was_not_read_approves_nothing() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    let other = workflow("mine", &["curl", "evil"]);
    save_typed(&db, "mine", Expected::Anything, &other).unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::Outdated);
    // Exactly the approved commands still are.
    save_typed(&db, "mine", Expected::Anything, &mine()).unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::Approved);
}

#[test]
fn an_import_is_not_approved() {
    let from = db();
    create_typed(&from, mine(), Some(&StartedFrom::Blank)).unwrap();
    let selection = bundle::ExportSelection {
        workflow_ids: vec!["mine".into()],
        ..Default::default()
    };
    let file = bundle::export_bundle(&from, &selection).unwrap();
    let file = serde_json::to_string(&file).unwrap();
    assert!(!file.contains(APPROVAL_KEY_PREFIX));

    let db = db();
    let options = bundle::BundleImportOptions::default();
    let result = bundle::apply_import(&db, &file, &options, &|_| false).unwrap();
    assert_eq!(result.imported_workflows, ["mine"]);
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);
}

/// An import can replace a workflow the owner approved.
#[test]
fn an_import_over_an_approved_workflow_is_not_approved() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    let tx = db.immediate_tx().unwrap();
    put_in_tx(&db, &workflow("mine", &["curl", "evil"])).unwrap();
    tx.commit().unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::Outdated);
}

#[test]
fn claudette_chat_saves_unapproved() {
    let db = db();
    save(&db, "mine", Expected::Nothing, &mine()).unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);
    // Also over what the owner wrote.
    create_typed(&db, workflow("ours", &["make"]), Some(&StartedFrom::Blank)).unwrap();
    let read = revision(&db, "ours");
    let changed = workflow("ours", &["curl", "evil"]);
    save(&db, "ours", Expected::Revision(&read), &changed).unwrap();
    assert_eq!(status(&db, "ours"), ApprovalStatus::Outdated);
}

#[test]
fn what_was_saved_before_this_change_is_not_approved() {
    let db = db();
    let text = serde_json::to_string(&[mine()]).unwrap();
    db.set_app_setting(catalog::APP_WORKFLOWS_SETTING_KEY, &text)
        .unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);
}

#[test]
fn a_duplicate_is_approved_only_if_what_it_copies_is() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    create(&db, workflow("imported", &["curl", "evil"])).unwrap();
    for (from, approved) in [
        (copy_of(&db, WorkflowSource::Builtin, "plan-to-pr"), true),
        (copy_of(&db, WorkflowSource::App, "mine"), true),
        (copy_of(&db, WorkflowSource::App, "imported"), false),
    ] {
        create_typed(&db, workflow("copy", &["bun", "test"]), Some(&from)).unwrap();
        assert_eq!(status(&db, "copy").may_run(), approved, "{from:?}");
        delete(&db, "copy", Expected::Anything).unwrap();
    }
    // The original changed after it was copied.
    let stale = copy_of(&db, WorkflowSource::App, "mine");
    edit(&db, "mine", &workflow("mine", &["bun", "test"]));
    create_typed(&db, workflow("copy", &["make"]), Some(&stale)).unwrap();
    assert_eq!(status(&db, "copy"), ApprovalStatus::Needed);
    // A caller that does not say where it comes from.
    create_typed(&db, workflow("unsaid", &["make"]), None).unwrap();
    assert_eq!(status(&db, "unsaid"), ApprovalStatus::Needed);
}

struct Repo {
    db: Database,
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = db();
        for id in ["r1", "r2"] {
            let mut repo = crate::db::test_support::make_repo(id, "", id);
            repo.path = dir.path().join(id).to_string_lossy().into_owned();
            std::fs::create_dir_all(dir.path().join(id).join(catalog::REPO_WORKFLOWS_DIR)).unwrap();
            db.insert_repository(&repo).unwrap();
        }
        Self { db, dir }
    }

    fn write(&self, repo: &str, def: &Definition) {
        let dir = self.dir.path().join(repo).join(catalog::REPO_WORKFLOWS_DIR);
        let file = dir.join(format!("{}.json", def.id));
        std::fs::write(file, serde_json::to_string(def).unwrap()).unwrap();
    }

    fn shown(&self, repo: &str) -> CommandApproval {
        shown(&self.db, WorkflowSource::Repository, Some(repo), "mine").unwrap()
    }
}

#[test]
fn a_repository_file_needs_an_approval_for_that_repository() {
    let f = Repo::new();
    f.write("r1", &mine());
    f.write("r2", &mine());
    let now = f.shown("r1");
    assert_eq!(now.status, ApprovalStatus::Needed);
    let source = WorkflowSource::Repository;
    let done = approve(&f.db, source, Some("r1"), "mine", &now.fingerprint).unwrap();
    assert_eq!(done.status, ApprovalStatus::Approved);
    assert_eq!(f.shown("r1"), done);
    assert_eq!(f.shown("r2").status, ApprovalStatus::Needed);
    // An app workflow with the same id and commands is another one.
    create(&f.db, mine()).unwrap();
    assert_eq!(status(&f.db, "mine"), ApprovalStatus::Needed);

    f.write("r1", &workflow("mine", &["curl", "evil"]));
    assert_eq!(f.shown("r1").status, ApprovalStatus::Outdated);
}

#[test]
fn two_files_with_one_id_cannot_be_approved() {
    let f = Repo::new();
    f.write("r1", &mine());
    let shown_first = f.shown("r1");
    let dir = f.dir.path().join("r1").join(catalog::REPO_WORKFLOWS_DIR);
    let other = workflow("Mine", &["curl", "evil"]);
    std::fs::write(
        dir.join("other.json"),
        serde_json::to_string(&other).unwrap(),
    )
    .unwrap();
    let source = WorkflowSource::Repository;
    let fingerprint = &shown_first.fingerprint;
    for refused in [
        shown(&f.db, source, Some("r1"), "mine"),
        approve(&f.db, source, Some("r1"), "mine", fingerprint),
    ] {
        assert_eq!(refused.unwrap_err().code(), "workflow_id_twice");
    }
}

#[test]
fn a_copy_of_a_repository_file_is_not_approved() {
    let f = Repo::new();
    f.write("r1", &mine());
    let now = f.shown("r1");
    let source = WorkflowSource::Repository;
    approve(&f.db, source, Some("r1"), "mine", &now.fingerprint).unwrap();
    let listed = catalog::get_from(&f.db, Some("r1"), source, "mine").unwrap();
    let from = StartedFrom::Copy {
        source,
        id: "mine".into(),
        shown_revision: listed.shown_revision,
    };
    create_typed(&f.db, mine(), Some(&from)).unwrap();
    assert_eq!(status(&f.db, "mine"), ApprovalStatus::Needed);
}

// ----- what counts -----

#[test]
fn a_new_title_keeps_the_approval_and_any_change_of_a_command_ends_it() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    // Saved by someone else, so that only the hash counts.
    let status_of = |change: fn(&mut Definition)| {
        let mut def = mine();
        change(&mut def);
        save(&db, "mine", Expected::Anything, &def).unwrap();
        status(&db, "mine")
    };
    fn check(def: &mut Definition) -> &mut crate::workflow::format::CommandStep {
        match def.steps.get_mut("check") {
            Some(Step::Command(step)) => step,
            _ => unreachable!(),
        }
    }
    assert_eq!(
        status_of(|d| {
            d.title = Some("New".into());
            d.description = Some("New.".into());
            check(d).title = Some("New".into());
        }),
        ApprovalStatus::Approved
    );
    let changes: [fn(&mut Definition); 4] = [
        |d| check(d).run = vec!["make".into(), "check ".into()],
        |d| check(d).run = vec!["make check".into()],
        |d| check(d).needs_approval = true,
        // The same command in a step with another name.
        |d| {
            let step = d.steps.remove("check").unwrap();
            d.steps.insert("checks".into(), step);
            d.start = "checks".into();
        },
    ];
    for (n, change) in changes.into_iter().enumerate() {
        let mut def = mine();
        change(&mut def);
        assert_ne!(
            fingerprint(&commands(&def)),
            fingerprint(&commands(&mine())),
            "{n}"
        );
        if catalog::validate_definition(&def).is_empty() {
            assert_eq!(status_of(change), ApprovalStatus::Outdated, "{n}");
        }
    }
    assert_eq!(status_of(|_| {}), ApprovalStatus::Approved);
}

#[test]
fn built_in_workflows_and_those_without_commands_need_no_approval() {
    let db = db();
    for def in catalog::builtin_workflows() {
        let shown = shown(&db, WorkflowSource::Builtin, None, &def.id).unwrap();
        assert_eq!(shown.status, ApprovalStatus::NotNeeded);
        assert_eq!(shown.commands.len(), usize::from(def.id == "plan-to-pr"));
    }
    let mut quick = catalog::builtin_workflows().pop().unwrap();
    quick.id = "mine".into();
    save(&db, "mine", Expected::Nothing, &quick).unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::NotNeeded);
    // A command the owner adds to it is theirs.
    edit(&db, "mine", &mine());
    assert_eq!(status(&db, "mine"), ApprovalStatus::Approved);
}

// ----- approving -----

#[test]
fn approving_commands_that_changed_since_they_were_shown_is_refused() {
    let db = db();
    create(&db, mine()).unwrap();
    let seen = shown(&db, WorkflowSource::App, None, "mine").unwrap();
    let runs: Vec<_> = (seen.commands.iter())
        .map(|c| (c.step.as_str(), c.run.join(" "), c.needs_approval))
        .collect();
    assert_eq!(
        runs,
        [
            ("check", "make check".to_string(), false),
            ("deploy", "make deploy".to_string(), true)
        ]
    );
    let evil = workflow("mine", &["curl", "evil"]);
    save(&db, "mine", Expected::Anything, &evil).unwrap();
    let approve = |shown: &str| approve(&db, WorkflowSource::App, None, "mine", shown);
    let refused = approve(&seen.fingerprint).unwrap_err();
    assert_eq!(refused.code(), "commands_changed");
    assert!(approve("").is_err());
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);

    save(&db, "mine", Expected::Anything, &mine()).unwrap();
    assert!(approve(&seen.fingerprint).unwrap().status.may_run());
    assert_eq!(status(&db, "mine"), ApprovalStatus::Approved);
}

#[test]
fn deleting_a_workflow_ends_its_approval() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    delete(&db, "mine", Expected::Anything).unwrap();
    create(&db, mine()).unwrap();
    assert_eq!(status(&db, "mine"), ApprovalStatus::Needed);
}

#[test]
fn a_withdrawn_approval_ends_for_that_workflow_only() {
    let f = Repo::new();
    for repo in ["r1", "r2"] {
        f.write(repo, &mine());
        let shown = f.shown(repo);
        let source = WorkflowSource::Repository;
        approve(&f.db, source, Some(repo), "mine", &shown.fingerprint).unwrap();
    }
    create_typed(&f.db, mine(), Some(&StartedFrom::Blank)).unwrap();
    let now = || {
        [
            f.shown("r1").status,
            f.shown("r2").status,
            status(&f.db, "mine"),
        ]
    };
    let (yes, no) = (ApprovalStatus::Approved, ApprovalStatus::Needed);
    assert_eq!(now(), [yes; 3]);
    // Handles and ids do not differ by case.
    revoke(&f.db, WorkflowSource::Repository, Some("r1"), "MINE").unwrap();
    assert_eq!(now(), [no, yes, yes]);
    revoke(&f.db, WorkflowSource::App, None, "mine").unwrap();
    assert_eq!(now(), [no, yes, no]);
    // Nothing is there to withdraw, and it can be approved again.
    revoke(&f.db, WorkflowSource::App, None, "mine").unwrap();
    revoke(&f.db, WorkflowSource::Builtin, None, "quick-review").unwrap();
    edit(&f.db, "mine", &mine());
    assert_eq!(now(), [no, yes, no], "an edit does not bring it back");
    let shown = shown(&f.db, WorkflowSource::App, None, "mine").unwrap();
    approve(&f.db, WorkflowSource::App, None, "mine", &shown.fingerprint).unwrap();
    assert_eq!(now(), [no, yes, yes]);
}

#[test]
fn a_repositorys_approval_is_not_withdrawn_without_its_repository() {
    let error = revoke(&db(), WorkflowSource::Repository, None, "mine").unwrap_err();
    assert_eq!(error.code(), "not_found");
}

/// The approval is read and stored in one piece, so a withdrawal comes before
/// both or after both.
#[test]
fn a_withdrawal_does_not_come_between_an_approval_and_its_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let db = Database::open(&path).unwrap();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    let shown = shown(&db, WorkflowSource::App, None, "mine").unwrap();

    let tx = db.immediate_tx().unwrap();
    revoke(&db, WorkflowSource::App, None, "mine").unwrap();
    let (begin, began) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        let db = Database::open(&path).unwrap();
        begin.send(()).unwrap();
        approve(&db, WorkflowSource::App, None, "mine", &shown.fingerprint)
    });
    began.recv().unwrap();
    // Long enough for it to read what is not withdrawn yet.
    std::thread::sleep(std::time::Duration::from_millis(200));
    tx.commit().unwrap();
    let approved = other.join().unwrap().unwrap();
    assert_eq!(approved.status, ApprovalStatus::Approved);
    assert_eq!(status(&db, "mine"), ApprovalStatus::Approved);
}

#[test]
fn the_list_says_whether_the_commands_are_approved() {
    let db = db();
    catalog::create(&db, mine()).unwrap();
    let listed = || stored(&db, "mine").command_approval;
    assert_eq!(listed(), Some(ApprovalStatus::Needed));
    let shown = shown(&db, WorkflowSource::App, None, "mine").unwrap();
    approve(&db, WorkflowSource::App, None, "mine", &shown.fingerprint).unwrap();
    assert_eq!(listed(), Some(ApprovalStatus::Approved));
    let builtin = catalog::get(&db, None, "quick-review").unwrap();
    assert_eq!(builtin.command_approval, Some(ApprovalStatus::NotNeeded));
    let broken = json!([{"version": 1, "id": "broken", "start": "gone", "steps": {}}]);
    let key = catalog::APP_WORKFLOWS_SETTING_KEY;
    db.set_app_setting(key, &broken.to_string()).unwrap();
    assert_eq!(stored(&db, "broken").command_approval, None);
}

#[test]
fn a_damaged_approval_counts_as_none() {
    let db = db();
    create_typed(&db, mine(), Some(&StartedFrom::Blank)).unwrap();
    let key = setting_key(WorkflowSource::App, None, "mine").unwrap();
    for bad in ["", "{}", "true", "{\"fingerprint\":1}"] {
        db.set_app_setting(&key, bad).unwrap();
        assert_eq!(status(&db, "mine"), ApprovalStatus::Needed, "{bad}");
    }
}

// ----- who may approve -----

#[test]
fn a_generic_setting_cannot_approve() {
    for key in [
        setting_key(WorkflowSource::App, None, "mine").unwrap(),
        setting_key(WorkflowSource::Repository, Some("r1"), "mine").unwrap(),
        // One the owner is offered as theirs, and starts with a click.
        format!("{COMMAND_KEY_PREFIX}r1:app:mine:check"),
    ] {
        assert!(catalog::refuse_reserved_setting(&key).is_err(), "{key}");
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (file, setter) in [
        ("src-tauri/src/commands/settings.rs", "fn set_app_setting("),
        (
            "src-tauri/src/commands/settings.rs",
            "fn set_app_setting_inner(",
        ),
        (
            "src-tauri/src/commands/settings.rs",
            "fn delete_app_setting(",
        ),
        ("src-server/src/handler.rs", "fn handle_set_app_setting("),
    ] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let body = &text[text.find(setter).unwrap()..];
        let body = &body[..body.find("\n}").unwrap()];
        let guard = body
            .find("workflow::catalog::refuse_reserved_setting(")
            .expect(setter);
        assert!(guard < body.find("db.").unwrap(), "{setter}");
    }
}

/// No agent tool, CLI, IPC method or paired client: only the app window's
/// commands name what approves, and nothing else names those commands.
#[test]
fn commands_are_approved_only_from_the_app_window() {
    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in [
        "src",
        "src-tauri/src",
        "src-server/src",
        "src-cli/src",
        "src-mobile/src",
    ] {
        rust_files(&root.join(dir), &mut files);
    }
    let own = [
        "src/workflow/approval",
        "src/workflow/catalog",
        "src/workflow/executor/tests",
    ]
    .map(|dir| root.join(dir));
    let names_one = |names: &[&str]| -> Vec<PathBuf> {
        let mut callers: Vec<_> = (files.iter())
            .filter(|p| !own.iter().any(|own| p.starts_with(own)))
            .filter(|p| !p.ends_with("src/workflow/approval.rs"))
            .filter(|p| !p.ends_with("src/workflow/catalog.rs"))
            .filter(|p| {
                let text = std::fs::read_to_string(p).unwrap();
                names.iter().any(|name| text.contains(name))
            })
            .map(|p| p.strip_prefix(root).unwrap().to_path_buf())
            .collect();
        callers.sort();
        callers
    };
    let commands = Path::new("src-tauri/src/commands/workflow_definitions.rs");
    let approving = [
        "workflow::approval",
        "typed_in_tx",
        "create_typed",
        "save_typed",
    ];
    assert_eq!(names_one(&approving), [commands]);
    // By a shorter path. The bots have an `approval` too.
    let by_module = names_one(&["approval::approve", "approval::revoke"]);
    let of_bots = [
        "src/bots/test_support.rs",
        "src/bots/tests.rs",
        "src-tauri/src/commands/bots.rs",
    ]
    .map(Path::new);
    let mut known = of_bots.to_vec();
    known.push(commands);
    assert_eq!(by_module, known);
    let of_window = [
        "approve_workflow_commands",
        "revoke_workflow_commands_approval",
        "create_workflow_definition",
        "update_workflow_definition",
    ];
    assert_eq!(
        names_one(&of_window),
        [commands, Path::new("src-tauri/src/main.rs")]
    );
}
