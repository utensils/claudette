use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use super::approval::{self, ApprovalStatus};
use super::effective::{self, BotSource};
use super::model::{self, BotIssue};
use super::role::{RoleBotError, role_as_bot};
use super::*;
use crate::config::load_config;
use crate::db::test_support::make_workspace;
use crate::db::{Database, NewReviewLink};
use crate::factory::recipe;
use crate::model::{
    AgentStatus, PromptSource, Recipe, RecipeAgent, RecipeRole, Repository, RoleKind, Workspace,
    WorkspaceStatus,
};

// ----- fixtures -----

struct Fixture {
    dir: tempfile::TempDir,
    db: Database,
    workspace: Workspace,
}

const REPO: &str = "repo-1";

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("claudette.db")).unwrap();
    add_repo(&db, REPO, dir.path());
    let workspace = Workspace {
        id: "ws-1".into(),
        repository_id: REPO.into(),
        name: "ws".into(),
        branch_name: "b".into(),
        worktree_path: None,
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: crate::model::CodeTrust::Trusted,
    };
    Fixture { dir, db, workspace }
}

fn add_repo(db: &Database, id: &str, path: &Path) {
    db.insert_repository(&Repository {
        id: id.into(),
        path: path.to_string_lossy().into_owned(),
        name: id.into(),
        path_slug: id.into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    })
    .unwrap();
}

impl Fixture {
    fn write_config(&self, text: &str) {
        std::fs::write(self.dir.path().join(".claudette.json"), text).unwrap();
    }

    fn write_bots(&self, bots: Value) {
        self.write_config(&json!({ "bots": bots }).to_string());
    }

    fn write_file(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn write_command(&self, name: &str, text: &str) {
        self.write_file(&format!(".claude/commands/{name}.md"), text);
    }

    fn list(&self) -> BotList {
        effective::list(&self.db, Some(REPO)).unwrap()
    }

    fn fingerprint(&self, handle: &str) -> String {
        let list = self.list();
        list.bots
            .iter()
            .find(|b| b.source == BotSource::Repository && b.entry.handle == handle)
            .and_then(|b| b.fingerprint.clone())
            .unwrap()
    }

    fn approve(&self, handle: &str, access: BotPermission) {
        approval::approve(&self.db, REPO, handle, &self.fingerprint(handle), access).unwrap();
    }

    fn check(&self, handle: &str, trust: WorkspaceTrust) -> Result<RunnableBot, BotRefusal> {
        check_run(&self.db, &self.workspace.repository_id, handle, trust)
    }

    fn check_trusted(&self, handle: &str) -> Result<RunnableBot, BotRefusal> {
        self.check(handle, WorkspaceTrust::Trusted)
    }
}

fn bot(handle: &str) -> Bot {
    Bot {
        handle: handle.into(),
        instructions: PromptSource {
            inline: Some("Look at the change.".into()),
            ..PromptSource::default()
        },
        ..Bot::default()
    }
}

fn runs_commands(_: &RecipeAgent) -> bool {
    false
}

fn create(db: &Database, bot: Bot) -> Result<Bot, BotError> {
    store::create(db, bot, &runs_commands).map(|s| s.bot)
}

fn repo_bot(handle: &str) -> Value {
    json!({ "handle": handle, "instructions": { "inline": "Look." } })
}

// ----- model -----

#[test]
fn access_defaults_to_read_only_review() {
    for text in [
        r#"{"handle": "a", "instructions": {"inline": "x"}}"#,
        r#"{"handle": "a", "instructions": {"inline": "x"}, "permission": ""}"#,
    ] {
        let bot: Bot = serde_json::from_str(text).unwrap();
        assert_eq!(bot.permission, BotPermission::Review);
        assert_eq!(bot.format_version, 1);
        assert_eq!(model::validate(&bot), []);
    }
    assert_eq!(Bot::default().permission.as_level(), "review");
}

#[test]
fn permission_levels_are_the_apps_and_ranked_from_least_access() {
    use crate::permissions::KNOWN_LEVELS;
    assert_eq!(KNOWN_LEVELS.len(), BotPermission::ALL.len());
    for level in KNOWN_LEVELS {
        let permission = BotPermission::from_level(level).unwrap();
        assert_eq!(serde_json::to_value(permission).unwrap(), json!(level));
    }
    assert!(BotPermission::ALL.is_sorted());
    assert_eq!(BotPermission::ALL[3], BotPermission::Full);
    // `review` allows everything `readonly` does and more.
    let tools = |p: BotPermission| crate::permissions::tools_for_level(p.as_level());
    let review = tools(BotPermission::Review);
    assert!(
        tools(BotPermission::Readonly)
            .iter()
            .all(|t| review.contains(t))
    );
    assert!(BotPermission::Readonly < BotPermission::Review);
}

#[test]
fn answer_formats_have_the_workflow_report_names() {
    let names: Vec<_> = [
        AnswerFormat::Findings,
        AnswerFormat::Worker,
        AnswerFormat::Plan,
        AnswerFormat::Text,
    ]
    .iter()
    .map(|f| serde_json::to_value(f).unwrap())
    .collect();
    assert_eq!(names, ["findings", "worker", "plan", "text"]);
}

#[test]
fn handles_are_letters_digits_and_hyphens() {
    for good in ["a", "security-reviewer", "Bot2", "9lives", &"a".repeat(64)] {
        assert!(model::is_valid_handle(good), "{good}");
    }
    for bad in [
        "",
        "-a",
        "a b",
        "a_b",
        "a.b",
        "@a",
        "a/b",
        "é",
        " a",
        &"a".repeat(65),
    ] {
        assert!(!model::is_valid_handle(bad), "{bad}");
    }
}

#[test]
fn validation_reports_each_problem() {
    let with = |change: &dyn Fn(&mut Bot)| {
        let mut b = bot("a");
        change(&mut b);
        model::validate(&b)
    };
    assert_eq!(with(&|_| {}), []);
    assert_eq!(
        with(&|b| b.format_version = 2),
        [BotIssue::UnsupportedFormatVersion { version: 2 }]
    );
    assert_eq!(
        with(&|b| b.instructions = PromptSource::default()),
        [BotIssue::NoInstructions]
    );
    assert_eq!(
        with(&|b| b.instructions.append = Some("builtin:nope".into())),
        [BotIssue::UnknownBuiltin {
            name: "nope".into()
        }]
    );
    assert_eq!(
        with(&|b| b.timeout_minutes = Some(0)),
        [BotIssue::ZeroTimeout]
    );
    assert_eq!(
        with(&|b| b.fallback = vec![RecipeAgent {
            prompt: Some(PromptSource::default()),
            ..RecipeAgent::default()
        }]),
        [BotIssue::PromptOnAgent]
    );
}

#[test]
fn builtin_bots_are_valid_and_only_the_implementer_edits_files() {
    let bots = builtin::builtin_bots();
    let mut handles: Vec<_> = bots.iter().map(|b| model::handle_key(&b.handle)).collect();
    handles.sort();
    handles.dedup();
    assert_eq!(handles.len(), bots.len());
    for bot in &bots {
        assert_eq!(model::validate(bot), [], "{}", bot.handle);
    }
    let access: Vec<_> = bots
        .iter()
        .map(|b| (b.handle.as_str(), b.permission))
        .collect();
    assert_eq!(
        access,
        [
            ("reviewer", BotPermission::Review),
            ("security-reviewer", BotPermission::Review),
            ("docs-reviewer", BotPermission::Review),
            ("planner", BotPermission::Review),
            ("implementer", BotPermission::Standard),
        ]
    );
    let text = bots[4].instructions.inline.as_deref().unwrap();
    assert!(text.contains("Do not commit, push"));
    assert!(text.contains("could not run under `unverified`"));
}

#[test]
fn a_slash_command_warns_for_each_agent_that_cannot_run_it() {
    let on = |backend: &str| RecipeAgent {
        backend_id: Some(backend.into()),
        ..RecipeAgent::default()
    };
    let lacks = |a: &RecipeAgent| a.backend_id.as_deref() == Some("codex");
    let db = Database::open_in_memory().unwrap();
    let mut b = bot("sec");
    b.instructions = PromptSource {
        command: Some("/security-review".into()),
        ..PromptSource::default()
    };
    b.agent = on("codex");
    b.fallback = vec![on("anthropic"), on("codex")];

    let saved = store::create(&db, b.clone(), &lacks).unwrap();
    let warning = |fallback| BotIssue::CommandPromptNotNative {
        fallback,
        name: "security-review".into(),
    };
    assert_eq!(saved.warnings, [warning(None), warning(Some(1))]);
    assert!(saved.warnings.iter().all(BotIssue::is_warning));
    // It was saved all the same.
    assert!(store::load(&db).unwrap()[0].usable().is_some());

    // Inline text is used before the command, so there is nothing to warn of.
    b.instructions.inline = Some("Look.".into());
    assert_eq!(store::update(&db, "sec", b, &lacks).unwrap().warnings, []);
}

// ----- app store -----

#[test]
fn app_bots_are_created_read_updated_and_deleted() {
    let db = Database::open_in_memory().unwrap();
    let mut b = bot("Helper");
    b.picture = Some(BotPicture::Emoji("🔒".into()));
    b.timeout_minutes = Some(5);
    create(&db, b.clone()).unwrap();
    let got = effective::get(&db, None, "helper").unwrap();
    assert_eq!(got.source, BotSource::App);
    assert_eq!(got.entry.usable(), Some(&b));

    b.handle = "renamed".into();
    b.permission = BotPermission::Standard;
    store::update(&db, "HELPER", b.clone(), &runs_commands).unwrap();
    assert_eq!(
        effective::get(&db, None, "helper"),
        Err(BotError::NotFound("helper".into()))
    );
    let got = effective::get(&db, None, "renamed").unwrap();
    assert_eq!(got.access, Some(BotPermission::Standard));

    store::delete(&db, "Renamed").unwrap();
    assert_eq!(store::load(&db).unwrap(), []);
    assert_eq!(
        store::delete(&db, "renamed"),
        Err(BotError::NotFound("renamed".into()))
    );
}

/// Every writer has its own connection, as another process would.
#[test]
fn changes_at_the_same_moment_are_all_kept() {
    const WRITERS: usize = 8;
    const EACH: usize = 10;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let db = Database::open(&path).unwrap();
    for w in 0..WRITERS {
        create(&db, bot(&format!("old-{w}"))).unwrap();
        create(&db, bot(&format!("edited-{w}"))).unwrap();
    }
    let start = std::sync::Barrier::new(WRITERS);
    std::thread::scope(|scope| {
        for w in 0..WRITERS {
            let (path, start) = (&path, &start);
            scope.spawn(move || {
                let db = Database::open(path).unwrap();
                start.wait();
                for n in 0..EACH {
                    create(&db, bot(&format!("new-{w}-{n}"))).unwrap();
                }
                store::delete(&db, &format!("old-{w}")).unwrap();
                let (from, to) = (format!("edited-{w}"), format!("renamed-{w}"));
                store::update(&db, &from, bot(&to), &runs_commands).unwrap();
            });
        }
    });
    let handles = store::load(&db).unwrap().into_iter().map(|e| e.handle);
    let handles: BTreeSet<String> = handles.collect();
    let renamed = (0..WRITERS).map(|w| format!("renamed-{w}"));
    let new = (0..WRITERS).flat_map(|w| (0..EACH).map(move |n| format!("new-{w}-{n}")));
    assert_eq!(handles, renamed.chain(new).collect());
}

#[test]
fn a_refused_change_leaves_the_database_free() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let db = Database::open(&path).unwrap();
    create(&db, bot("alpha")).unwrap();
    create(&db, bot("alpha")).unwrap_err();
    store::delete(&db, "nobody").unwrap_err();
    let other = Database::open(&path).unwrap();
    create(&other, bot("beta")).unwrap();
    assert_eq!(store::load(&db).unwrap().len(), 2);
}

#[test]
fn app_handles_are_unique_ignoring_case() {
    let db = Database::open_in_memory().unwrap();
    create(&db, bot("alpha")).unwrap();
    create(&db, bot("beta")).unwrap();
    assert_eq!(
        create(&db, bot("ALPHA")),
        Err(BotError::HandleTaken("ALPHA".into()))
    );
    assert_eq!(
        store::update(&db, "beta", bot("Alpha"), &runs_commands),
        Err(BotError::HandleTaken("Alpha".into()))
    );
    // Changing only the case of its own handle is not a clash.
    store::update(&db, "beta", bot("Beta"), &runs_commands).unwrap();
    let handles: Vec<_> = store::load(&db)
        .unwrap()
        .into_iter()
        .map(|e| e.handle)
        .collect();
    assert_eq!(handles, ["alpha", "Beta"]);
}

#[test]
fn an_invalid_app_bot_is_not_saved() {
    let db = Database::open_in_memory().unwrap();
    assert!(matches!(
        create(&db, bot("not ok")),
        Err(BotError::Invalid(_))
    ));
    assert_eq!(db.get_app_setting(store::APP_BOTS_SETTING_KEY), Ok(None));
}

#[test]
fn a_builtin_is_replaced_by_an_app_bot_and_comes_back_when_it_is_deleted() {
    let db = Database::open_in_memory().unwrap();
    assert_eq!(
        store::update(&db, "Reviewer", bot("reviewer"), &runs_commands),
        Err(BotError::BuiltinReadOnly("Reviewer".into()))
    );
    assert_eq!(
        store::delete(&db, "reviewer"),
        Err(BotError::BuiltinReadOnly("reviewer".into()))
    );
    create(&db, bot("REVIEWER")).unwrap();
    assert_eq!(
        effective::get(&db, None, "reviewer").unwrap().source,
        BotSource::App
    );
    store::delete(&db, "reviewer").unwrap();
    assert_eq!(
        effective::get(&db, None, "reviewer").unwrap().source,
        BotSource::Builtin
    );
}

#[test]
fn saving_keeps_stored_bots_this_version_cannot_read() {
    let db = Database::open_in_memory().unwrap();
    let newer = r#"{"handle":"future","format_version":2,"agent":["a","b"],"new":1.50}"#;
    db.set_app_setting(
        store::APP_BOTS_SETTING_KEY,
        &format!(r#"[{newer},{{"handle":"odd","permission":"root"}}]"#),
    )
    .unwrap();
    let entries = store::load(&db).unwrap();
    assert_eq!(
        entries[0].issues,
        [BotIssue::UnsupportedFormatVersion { version: 2 }]
    );
    assert!(matches!(
        entries[1].issues[..],
        [BotIssue::Malformed { .. }]
    ));

    create(&db, bot("mine")).unwrap();
    let stored = db
        .get_app_setting(store::APP_BOTS_SETTING_KEY)
        .unwrap()
        .unwrap();
    assert!(stored.contains(newer), "{stored}");
    assert!(stored.contains(r#""permission":"root""#));
    // They hold their handles, and can still be deleted.
    assert!(matches!(
        create(&db, bot("future")),
        Err(BotError::HandleTaken(_))
    ));
    store::delete(&db, "future").unwrap();
    store::delete(&db, "odd").unwrap();
    assert_eq!(store::load(&db).unwrap().len(), 1);
}

#[test]
fn a_stored_value_that_is_not_a_list_is_an_error_and_is_kept() {
    let db = Database::open_in_memory().unwrap();
    db.set_app_setting(store::APP_BOTS_SETTING_KEY, "{oops")
        .unwrap();
    assert!(matches!(store::load(&db), Err(BotError::Settings(_))));
    assert!(create(&db, bot("a")).is_err());
    assert_eq!(
        db.get_app_setting(store::APP_BOTS_SETTING_KEY).unwrap(),
        Some("{oops".into())
    );
}

#[test]
fn bots_saved_at_the_same_time_are_all_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = Arc::new(dir.path().join("claudette.db"));
    Database::open(&path).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let (path, barrier) = (path.clone(), barrier.clone());
            std::thread::spawn(move || {
                let db = Database::open(&path).unwrap();
                barrier.wait();
                for i in 0..5 {
                    create(&db, bot(&format!("bot-{t}-{i}"))).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(store::load(&db).unwrap().len(), 40);
}

// ----- effective list -----

#[test]
fn the_effective_list_marks_each_bot_with_its_source_and_the_winner_of_a_clash() {
    let f = fixture();
    create(&f.db, bot("shared")).unwrap();
    f.write_bots(json!([
        repo_bot("Shared"),
        repo_bot("REVIEWER"),
        repo_bot("deploy")
    ]));
    let list = f.list();
    let row = |source, handle: &str| {
        list.bots
            .iter()
            .find(|b| b.source == source && b.entry.handle == handle)
            .unwrap()
            .shadowed_by
    };
    assert_eq!(row(BotSource::App, "shared"), None);
    assert_eq!(row(BotSource::Builtin, "reviewer"), None);
    assert_eq!(row(BotSource::Repository, "deploy"), None);
    // App, then built-in, then repository.
    assert_eq!(row(BotSource::Repository, "Shared"), Some(BotSource::App));
    assert_eq!(
        row(BotSource::Repository, "REVIEWER"),
        Some(BotSource::Builtin)
    );
    assert_eq!(list.find("shared").unwrap().source, BotSource::App);
    assert_eq!(list.find("Reviewer").unwrap().source, BotSource::Builtin);

    // Even approved, a repository bot does not take over a known handle.
    f.approve("REVIEWER", BotPermission::Full);
    let run = f.check_trusted("reviewer").unwrap();
    assert_eq!(run.source(), BotSource::Builtin);

    // Without a repository, only the app's and the built-ins.
    let list = effective::list(&f.db, None).unwrap();
    assert!(list.bots.iter().all(|b| b.source != BotSource::Repository));

    let json = serde_json::to_value(f.list().find("deploy").unwrap()).unwrap();
    assert_eq!(json["source"], "repository");
    assert_eq!(json["handle"], "deploy");
    assert_eq!(json["approval"], "needed");
    assert_eq!(json["access"], Value::Null);
}

/// A repository could have an `implementer` before the app did.
#[test]
fn a_repositorys_implementer_is_not_replaced_by_the_built_in() {
    let f = fixture();
    let run = f.check_trusted("implementer").unwrap();
    assert_eq!(run.source(), BotSource::Builtin);
    assert_eq!(run.permission(), BotPermission::Standard);

    f.write_bots(json!([repo_bot("Implementer")]));
    let list = f.list();
    assert_eq!(
        list.find("implementer").unwrap().source,
        BotSource::Repository
    );
    let builtin = list
        .bots
        .iter()
        .find(|b| b.source == BotSource::Builtin && b.entry.handle == "implementer")
        .unwrap();
    assert_eq!(builtin.shadowed_by, Some(BotSource::Repository));

    // It needs what any repository bot needs, and until then neither runs.
    assert!(matches!(
        f.check_trusted("implementer"),
        Err(BotRefusal::NeedsApproval { .. })
    ));
    f.approve("Implementer", BotPermission::Review);
    let run = f.check_trusted("implementer").unwrap();
    assert_eq!(run.source(), BotSource::Repository);
    assert_eq!(run.permission(), BotPermission::Review);
    assert!(matches!(
        f.check("implementer", WorkspaceTrust::Untrusted),
        Err(BotRefusal::WorkspaceNotTrusted { .. })
    ));

    // The owner's own wins over both.
    create(&f.db, bot("implementer")).unwrap();
    let run = f.check_trusted("implementer").unwrap();
    assert_eq!(run.source(), BotSource::App);
}

/// The file that cannot be read may define one.
#[test]
fn the_built_in_implementer_does_not_run_while_the_repositorys_bots_are_unreadable() {
    let f = fixture();
    f.write_config("{nope");
    let list = f.list();
    let builtin = list.find("implementer").unwrap();
    assert_eq!(builtin.access, None);
    assert_eq!(builtin.unavailable, Some(Unavailable::RepositoryUnreadable));
    assert!(matches!(
        f.check_trusted("implementer"),
        Err(BotRefusal::Unreadable { .. })
    ));
}

/// The owner approved a read-only bot; another branch must not turn a call of it
/// into a call of one that edits files.
#[test]
fn the_built_in_implementer_does_not_replace_an_approved_bot_that_is_gone() {
    let f = fixture();
    for (gone, bots) in [
        ("removed", json!([])),
        (
            "unreadable handle",
            json!([{ "handle": 7, "instructions": { "inline": "Look." } }]),
        ),
    ] {
        f.write_bots(json!([repo_bot("Implementer")]));
        f.approve("Implementer", BotPermission::Review);
        f.write_bots(bots);
        let list = f.list();
        let builtin = list.find("implementer").unwrap();
        assert_eq!(builtin.source, BotSource::Builtin, "{gone}");
        assert_eq!(builtin.access, None, "{gone}");
        assert_eq!(builtin.unavailable, Some(Unavailable::ApprovalLeft));
        assert_eq!(
            f.check_trusted("implementer"),
            Err(BotRefusal::ApprovedBotGone {
                handle: "implementer".into()
            }),
            "{gone}"
        );

        // Withdrawing it by the built-in's handle is enough.
        approval::revoke(&f.db, REPO, "implementer").unwrap();
        assert_eq!(f.list().find("implementer").unwrap().unavailable, None);
        let run = f.check_trusted("implementer").unwrap();
        assert_eq!(run.source(), BotSource::Builtin, "{gone}");
    }
    // Only for the handle that yields: the others were never the repository's.
    f.write_bots(json!([repo_bot("reviewer")]));
    f.approve("reviewer", BotPermission::Review);
    f.write_bots(json!([]));
    assert!(f.check_trusted("reviewer").is_ok());
}

#[test]
fn an_unusable_app_bot_still_holds_its_handle() {
    let f = fixture();
    db_app_raw(&f.db, r#"[{"handle":"deploy","format_version":9}]"#);
    f.write_bots(json!([repo_bot("deploy")]));
    f.approve("deploy", BotPermission::Review);
    assert!(matches!(
        f.check_trusted("deploy"),
        Err(BotRefusal::Invalid { .. })
    ));
}

fn db_app_raw(db: &Database, text: &str) {
    db.set_app_setting(store::APP_BOTS_SETTING_KEY, text)
        .unwrap();
}

#[test]
fn an_unreadable_repository_file_hides_no_other_bot() {
    let f = fixture();
    for broken in ["{nope", r#"{"bots": "none"}"#] {
        f.write_config(broken);
        let list = f.list();
        assert!(list.repository_problem.is_some(), "{broken}");
        assert!(f.check_trusted("reviewer").is_ok(), "{broken}");
        assert!(matches!(
            f.check_trusted("deploy"),
            Err(BotRefusal::Unreadable { .. })
        ));
    }
}

// ----- `.claudette.json` -----

const OTHER_KEYS: &str =
    r#""scripts": {"setup": "echo hi"}, "instructions": "Use Rust", "factory": {"max_workers": 2}"#;

fn load_with(bots: &str) -> crate::config::ClaudetteConfig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".claudette.json"),
        format!("{{{OTHER_KEYS}{bots}}}"),
    )
    .unwrap();
    let config = load_config(dir.path()).unwrap().unwrap();
    assert_eq!(
        config.scripts.as_ref().unwrap().setup.as_deref(),
        Some("echo hi")
    );
    assert_eq!(config.instructions.as_deref(), Some("Use Rust"));
    assert_eq!(config.factory.as_ref().unwrap().max_workers, Some(2));
    config
}

#[test]
fn config_without_bots_loads_as_before() {
    for none in ["", r#", "bots": null"#, r#", "bots": []"#] {
        let config = load_with(none);
        assert_eq!(config.bots, RepoBots::default());
        assert_eq!(config.warnings, Vec::<String>::new());
    }
}

#[test]
fn config_with_one_invalid_bot_keeps_the_rest() {
    let good = r#"{"handle": "good", "instructions": {"inline": "x"}}"#;
    for bad in [
        "5",
        "null",
        r#"{"handle": "bad", "permission": "root"}"#,
        r#"{"handle": "bad", "timeout_minutes": 1e999}"#,
        r#"{"handle": "bad", "name": "\ud800"}"#,
        r#"{"handle": "bad", "permission": "review", "permission": "full"}"#,
        r#"{"handle": "bad"}"#,
        r#"{"handle": "bad one", "instructions": {"inline": "x"}}"#,
        r#"{"handle": "bad", "format_version": 2, "instructions": 4}"#,
    ] {
        let config = load_with(&format!(r#", "bots": [{bad}, {good}]"#));
        let entries = &config.bots.entries;
        assert_eq!(entries.len(), 2, "{bad}");
        assert!(entries[0].usable().is_none(), "{bad}");
        assert_eq!(entries[1].usable().unwrap().handle, "good", "{bad}");
        assert_eq!(config.warnings.len(), 1, "{bad}: {:?}", config.warnings);
        assert!(
            config.warnings[0].starts_with("Ignoring bot 1"),
            "{:?}",
            config.warnings
        );
    }
}

#[test]
fn config_with_an_unreadable_bots_key_keeps_the_other_keys() {
    for bad in [
        r#", "bots": "x""#,
        r#", "bots": {"a": 1}"#,
        r#", "bots": [], "bots": []"#,
        r#", "bots": 1e999"#,
    ] {
        let config = load_with(bad);
        assert_eq!(config.bots.entries, [], "{bad}");
        assert!(config.bots.problem.is_some(), "{bad}");
        assert_eq!(config.warnings.len(), 1, "{bad}");
        assert!(config.warnings[0].starts_with("Ignoring \"bots\""));
    }
}

#[test]
fn config_bots_with_the_same_handle_keep_the_first() {
    let config = load_with(
        r#", "bots": [{"handle": "a", "instructions": {"inline": "1"}},
                      {"handle": "A", "instructions": {"inline": "2"}}]"#,
    );
    let entries = &config.bots.entries;
    assert!(entries[0].usable().is_some());
    assert_eq!(
        entries[1].issues,
        [BotIssue::DuplicateHandle { handle: "A".into() }]
    );
}

// ----- approval -----

#[test]
fn a_repository_bot_needs_approval_and_only_for_its_own_repository() {
    let f = fixture();
    let other = tempfile::tempdir().unwrap();
    add_repo(&f.db, "repo-2", other.path());
    f.write_bots(json!([repo_bot("deploy")]));
    std::fs::copy(
        f.dir.path().join(".claudette.json"),
        other.path().join(".claudette.json"),
    )
    .unwrap();
    let refused = BotRefusal::NeedsApproval {
        handle: "deploy".into(),
    };
    assert_eq!(f.check_trusted("deploy"), Err(refused.clone()));

    f.approve("deploy", BotPermission::Review);
    let run = f.check_trusted("DEPLOY").unwrap();
    assert_eq!(run.source(), BotSource::Repository);
    assert_eq!(run.timeout_minutes(), model::DEFAULT_TIMEOUT_MINUTES);
    let elsewhere = Workspace {
        repository_id: "repo-2".into(),
        ..f.workspace.clone()
    };
    assert_eq!(
        check_run(
            &f.db,
            &elsewhere.repository_id,
            "deploy",
            WorkspaceTrust::Trusted
        ),
        Err(refused.clone())
    );

    approval::revoke(&f.db, REPO, "Deploy").unwrap();
    assert_eq!(f.check_trusted("deploy"), Err(refused));
}

/// Every field, so none can change without a new approval. `handle` changes
/// the approval's key as well, so only its case is changed here.
#[test]
fn editing_any_field_of_an_approved_bot_needs_approval_again() {
    let f = fixture();
    let base = json!({
        "handle": "deploy",
        "name": "Deploy",
        "picture": {"icon": "a"},
        "purpose": "p",
        "instructions": {"inline": "Look."},
        "agent": {"backend_id": "anthropic", "model": "opus", "effort": "low"},
        "fallback": [],
        "permission": "standard",
        "answer_format": "text",
        "timeout_minutes": 5
    });
    let edits = [
        ("/handle", json!("Deploy")),
        ("/name", json!("x")),
        ("/picture", json!({"emoji": "a"})),
        ("/purpose", json!("x")),
        ("/instructions", json!({"inline": "Delete."})),
        ("/instructions", json!({"inline": "Look.", "append": "x"})),
        ("/instructions", json!({"skill": "look"})),
        ("/instructions", json!({"command": "look"})),
        ("/instructions", json!({"builtin": "worker"})),
        ("/agent/backend_id", json!("codex")),
        ("/agent/model", json!("x")),
        ("/agent/effort", json!("high")),
        ("/fallback", json!([{}])),
        ("/permission", json!("full")),
        ("/answer_format", json!("plan")),
        ("/timeout_minutes", json!(6)),
    ];
    // Every field a bot is stored with is edited above.
    let stored = serde_json::to_value(Bot::default()).unwrap();
    for field in stored.as_object().unwrap().keys() {
        assert!(
            field == "format_version" || edits.iter().any(|(p, _)| p[1..].starts_with(field)),
            "{field} is not covered"
        );
    }

    f.write_command("look", "Look.");
    f.write_bots(json!([base]));
    f.approve("deploy", BotPermission::Standard);
    for (path, value) in edits {
        let mut edited = base.clone();
        *edited.pointer_mut(path).unwrap() = value;
        f.write_bots(json!([edited]));
        assert!(
            matches!(
                f.check_trusted("deploy"),
                Err(BotRefusal::ApprovalOutdated { .. })
            ),
            "{path}"
        );
        assert_eq!(
            f.list().find("deploy").unwrap().approval,
            ApprovalStatus::Outdated
        );
    }
    f.write_bots(json!([base]));
    assert!(f.check_trusted("deploy").is_ok());
}

/// The run gets the text that was approved, and any change to the file, even
/// to its front matter, needs approval again.
#[test]
fn approval_covers_the_text_of_a_skill_or_command() {
    let f = fixture();
    for (source, path) in [
        ("skill", ".claude/skills/audit/SKILL.md"),
        ("command", ".claude/commands/audit.md"),
    ] {
        let _ = std::fs::remove_dir_all(f.dir.path().join(".claude"));
        let text = "---\ndescription: d\n---\n\nAudit $ARGUMENTS it.\n";
        f.write_file(path, text);
        f.write_bots(json!([{ "handle": "audit", "instructions": { source: "/audit" } }]));
        f.approve("audit", BotPermission::Review);
        let run = f.check_trusted("audit").unwrap();
        assert_eq!(run.instruction_text().as_deref(), Some("Audit  it."));

        for changed in [text.replace("Audit", "Delete"), text.replace("d\n", "e\n")] {
            let shown = f.fingerprint("audit");
            f.write_file(path, &changed);
            assert_eq!(
                f.check_trusted("audit"),
                Err(BotRefusal::ApprovalOutdated {
                    handle: "audit".into()
                })
            );
            // What the owner was shown is not what is there now.
            assert_eq!(
                approval::approve(&f.db, REPO, "audit", &shown, BotPermission::Review),
                Err(BotError::ContentChanged("audit".into()))
            );
            f.write_file(path, text);
            assert!(f.check_trusted("audit").is_ok());
        }
    }
}

/// `/look` as inline text would run a command file nobody approved.
#[test]
fn a_repository_bots_inline_text_cannot_start_with_a_slash_command() {
    let f = fixture();
    f.write_command("look", "Look.");
    let write = |inline: &str| {
        f.write_bots(json!([{ "handle": "audit", "instructions": { "inline": inline } }]));
    };
    for inline in ["/look", " \n/look at auth"] {
        write(inline);
        let Err(BotRefusal::Invalid { issues, .. }) = f.check_trusted("audit") else {
            panic!("{inline:?} was accepted");
        };
        let is_it = |i: &BotIssue| matches!(i, BotIssue::InstructionsUnreadable { name, .. } if name == "/look");
        assert!(issues.iter().any(is_it), "{issues:?}");
    }
    write("Look at a/b, then /look.");
    f.approve("audit", BotPermission::Review);
    assert!(f.check_trusted("audit").is_ok());
}

#[test]
fn a_repository_bot_whose_skill_file_cannot_be_used_is_refused() {
    let f = fixture();
    let name = "audit".to_string();
    let issue = |f: &Fixture| match f.check_trusted("audit") {
        Err(BotRefusal::Invalid { mut issues, .. }) => issues.remove(0),
        other => panic!("{other:?}"),
    };
    let write = |skill: &str| {
        f.write_bots(json!([{ "handle": "audit", "instructions": { "skill": skill } }]));
    };
    let path = ".claude/skills/audit/SKILL.md";
    f.write_file(path, "Audit it.");
    write("audit");
    let shown = f.fingerprint("audit");
    f.approve("audit", BotPermission::Review);
    let file = f.dir.path().join(path);

    std::fs::remove_file(&file).unwrap();
    assert_eq!(issue(&f), BotIssue::InstructionsMissing { name });
    assert!(matches!(
        approval::approve(&f.db, REPO, "audit", &shown, BotPermission::Review),
        Err(BotError::Invalid(_))
    ));

    let unreadable = |f: &Fixture| match issue(f) {
        BotIssue::InstructionsUnreadable { message, .. } => message,
        other => panic!("{other:?}"),
    };
    std::fs::write(&file, [0xff, 0xfe]).unwrap();
    unreadable(&f);
    std::fs::write(&file, "---\na: b\n---\n").unwrap();
    assert!(unreadable(&f).contains("no text"));
    let limit = instructions::MAX_INSTRUCTION_BYTES as usize;
    std::fs::write(&file, "x".repeat(limit + 1)).unwrap();
    assert!(unreadable(&f).contains("longer"));
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret");
        std::fs::write(&secret, "a key").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&secret, &file).unwrap();
        assert!(unreadable(&f).contains("outside"));
    }

    // A name that is a path never reaches the disk.
    write("../../audit");
    assert!(matches!(issue(&f), BotIssue::InstructionsMissing { .. }));
}

#[test]
fn approving_a_bot_that_changed_since_it_was_shown_is_refused() {
    let f = fixture();
    f.write_bots(json!([repo_bot("deploy")]));
    let shown = f.fingerprint("deploy");
    f.write_bots(json!([
        {"handle": "deploy", "instructions": {"inline": "Something else."}}
    ]));
    assert_eq!(
        approval::approve(&f.db, REPO, "deploy", &shown, BotPermission::Review),
        Err(BotError::ContentChanged("deploy".into()))
    );
    assert!(f.check_trusted("deploy").is_err());
}

#[test]
fn a_repository_bot_gets_the_access_the_owner_grants_not_what_it_asks_for() {
    let f = fixture();
    let mut asks_full = repo_bot("deploy");
    asks_full["permission"] = json!("full");
    f.write_bots(json!([asks_full]));
    for granted in BotPermission::ALL {
        f.approve("deploy", granted);
        let run = f.check_trusted("deploy").unwrap();
        assert_eq!(run.permission(), granted);
        assert_eq!(run.bot().permission, granted);
        assert_eq!(f.list().find("deploy").unwrap().access, Some(granted));
    }

    // Never above the grant, nor above what the bot asks for.
    for asked in BotPermission::ALL {
        let mut asks = repo_bot("deploy");
        asks["permission"] = json!(asked);
        f.write_bots(json!([asks]));
        for granted in BotPermission::ALL {
            f.approve("deploy", granted);
            let got = f.check_trusted("deploy").unwrap().permission();
            assert!(got <= granted && got <= asked, "{asked:?} {granted:?}");
            assert!(got == granted || got == asked);
        }
    }
}

#[test]
fn an_unreadable_stored_approval_is_no_approval() {
    let f = fixture();
    f.write_bots(json!([repo_bot("deploy")]));
    f.approve("deploy", BotPermission::Review);
    let key =
        f.db.list_app_settings_with_prefix(approval::APPROVAL_KEY_PREFIX)
            .unwrap()[0]
            .0
            .clone();
    let no_access = json!({ "fingerprint": f.fingerprint("deploy") }).to_string();
    for bad in ["", "true", no_access.as_str()] {
        f.db.set_app_setting(&key, bad).unwrap();
        assert!(
            matches!(
                f.check_trusted("deploy"),
                Err(BotRefusal::NeedsApproval { .. })
            ),
            "{bad}"
        );
    }
}

#[test]
fn generic_settings_writes_cannot_touch_bots_or_approvals() {
    let f = fixture();
    f.write_bots(json!([repo_bot("deploy")]));
    f.approve("deploy", BotPermission::Review);
    create(&f.db, bot("mine")).unwrap();
    let keys: Vec<_> =
        f.db.list_app_settings_with_prefix("")
            .unwrap()
            .into_iter()
            .map(|(key, _)| key)
            .filter(|key| key.contains("bot"))
            .collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    for key in keys {
        assert!(refuse_reserved_setting(&key).is_err(), "{key}");
    }
    assert!(refuse_reserved_setting("worktree_base_dir").is_ok());
}

/// Approving is the owner's: the only caller is the app window's command.
/// Reads the sources because the other crates are not dependencies of this
/// one. Also checks that both generic setters refuse the reserved keys.
#[test]
fn bots_are_approved_only_from_the_app_window() {
    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if !path.ends_with("node_modules") {
                    rust_files(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["src", "src-tauri/src", "src-server/src", "src-cli/src"] {
        rust_files(&root.join(dir), &mut files);
    }
    let own = root.join("src/bots");
    let mut callers: Vec<_> = files
        .iter()
        .filter(|p| !p.starts_with(&own))
        .filter(|p| {
            let text = std::fs::read_to_string(p).unwrap();
            ["approve_repository_bot", "bots::approval", "bot_approval:"]
                .iter()
                .any(|name| text.contains(name))
        })
        .map(|p| p.strip_prefix(root).unwrap().to_path_buf())
        .collect();
    callers.sort();
    assert_eq!(
        callers,
        [
            Path::new("src-tauri/src/commands/bots.rs"),
            Path::new("src-tauri/src/main.rs"),
        ]
    );

    for (file, setter) in [
        ("src-tauri/src/commands/settings.rs", "fn set_app_setting("),
        (
            "src-tauri/src/commands/settings.rs",
            "fn delete_app_setting(",
        ),
        ("src-server/src/handler.rs", "fn handle_set_app_setting("),
    ] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let body = &text[text.find(setter).unwrap()..];
        let body = &body[..body.find("\n}").unwrap()];
        let guard = body.find("refuse_reserved_setting(").expect(setter);
        assert!(guard < body.find("db.").unwrap(), "{setter}");
    }
}

// ----- trust -----

#[test]
fn a_repository_bot_runs_only_in_a_workspace_known_to_be_trusted() {
    let f = fixture();
    f.write_bots(json!([repo_bot("deploy")]));
    f.approve("deploy", BotPermission::Review);
    assert!(f.check("deploy", WorkspaceTrust::Trusted).is_ok());
    for trust in [WorkspaceTrust::Untrusted, WorkspaceTrust::Unknown] {
        assert_eq!(
            f.check("deploy", trust),
            Err(BotRefusal::WorkspaceNotTrusted {
                handle: "deploy".into(),
                trust
            })
        );
    }
}

#[test]
fn app_and_builtin_bots_do_not_depend_on_trust() {
    let f = fixture();
    let mut mine = bot("mine");
    mine.permission = BotPermission::Full;
    create(&f.db, mine).unwrap();
    for trust in [
        WorkspaceTrust::Trusted,
        WorkspaceTrust::Untrusted,
        WorkspaceTrust::Unknown,
    ] {
        assert_eq!(
            f.check("mine", trust).unwrap().permission(),
            BotPermission::Full
        );
        assert_eq!(
            f.check("reviewer", trust).unwrap().permission(),
            BotPermission::Review
        );
    }
    assert_eq!(
        f.check_trusted("nobody"),
        Err(BotRefusal::UnknownBot {
            handle: "nobody".into()
        })
    );
    assert_eq!(
        f.check_trusted(""),
        Err(BotRefusal::UnknownBot { handle: "".into() })
    );
}

// ----- pull request reviews -----

#[test]
fn a_review_workspace_lists_no_bot_that_can_edit_files() {
    let f = fixture();
    let with = |handle: &str, permission| Bot {
        permission,
        ..bot(handle)
    };
    create(&f.db, with("fixer", BotPermission::Standard)).unwrap();
    create(&f.db, with("root", BotPermission::Full)).unwrap();
    create(&f.db, with("reader", BotPermission::Readonly)).unwrap();
    // It holds the built-in's handle, so neither may be called by it.
    create(&f.db, with("reviewer", BotPermission::Full)).unwrap();
    let asks_to_edit = |handle: &str| {
        let mut bot = repo_bot(handle);
        bot["permission"] = json!("standard");
        bot
    };
    f.write_bots(json!([
        asks_to_edit("patch"),
        asks_to_edit("look"),
        repo_bot("new")
    ]));
    // What the owner granted decides, not what the file asks for.
    f.approve("patch", BotPermission::Standard);
    f.approve("look", BotPermission::Review);

    f.db.insert_workspace(&make_workspace("plain", REPO, "plain"))
        .unwrap();
    let link = NewReviewLink {
        number: 7,
        url: "https://github.com/o/r/pull/7",
        title: "t",
        head_sha: "abc",
    };
    f.db.insert_review_workspace(&make_workspace("review", REPO, "review-7"), link)
        .unwrap();
    let list = |workspace: &str| {
        effective::list_for_workspace(&f.db, Some(REPO), workspace)
            .unwrap()
            .bots
    };

    let all = f.list().bots;
    assert_eq!(list("plain"), all);
    let mut expected = all;
    expected.retain(|b| {
        let gone = ["fixer", "root", "patch", "implementer"].contains(&b.entry.handle.as_str())
            || (b.source == BotSource::App && b.entry.handle == "reviewer");
        !gone
    });
    let shown = list("review");
    assert_eq!(shown, expected);
    let has = |handle: &str| shown.iter().any(|b| b.entry.handle == handle);
    assert!(has("reader") && has("look") && has("new") && has("planner"));
    let builtin = shown.iter().find(|b| b.entry.handle == "reviewer").unwrap();
    assert_eq!(builtin.shadowed_by, Some(BotSource::App));
}

// ----- recipe roles -----

#[test]
fn a_recipe_role_reads_as_an_unnamed_bot_with_its_kinds_defaults() {
    let mut recipe = recipe::default_recipe();
    recipe.roles.push(RecipeRole {
        id: "bare".into(),
        kind: RoleKind::Implement,
        agents: vec![RecipeAgent::default()],
        ..RecipeRole::default()
    });
    let review = role_as_bot(&recipe, "review", 0).unwrap();
    assert_eq!(review.handle, "");
    assert_eq!(review.name, "Review");
    assert_eq!(review.instructions.builtin.as_deref(), Some("reviewer"));
    assert_eq!(review.permission, BotPermission::Review);
    assert_eq!(review.answer_format, AnswerFormat::Findings);
    assert_eq!(review.timeout_minutes, Some(20));

    // The role sets no permission, prompt or timeout: the kind's apply.
    let bare = role_as_bot(&recipe, "bare", 0).unwrap();
    assert_eq!(bare.permission, BotPermission::Full);
    assert_eq!(bare.instructions.builtin.as_deref(), Some("worker"));
    assert_eq!(bare.answer_format, AnswerFormat::Worker);
    assert_eq!(bare.timeout_minutes, Some(45));

    // Unnamed, so it is not one that can be saved.
    assert_eq!(
        model::validate(&bare),
        [BotIssue::InvalidHandle { handle: "".into() }]
    );
    assert_eq!(
        role_as_bot(&recipe, "bare", 1),
        Err(RoleBotError::NoMember(1))
    );
    assert!(matches!(
        role_as_bot(&recipe, "nope", 0),
        Err(RoleBotError::Role(_))
    ));
    recipe.roles.last_mut().unwrap().permission = "root".into();
    assert_eq!(
        role_as_bot(&recipe, "bare", 0),
        Err(RoleBotError::UnknownPermission("root".into()))
    );
}

#[test]
fn a_recipe_reviewer_with_its_own_prompt_keeps_it_as_a_bot() {
    let mut recipe = recipe::default_recipe();
    let own = PromptSource {
        command: Some("security-review".into()),
        ..PromptSource::default()
    };
    let review = recipe.roles.iter_mut().find(|r| r.id == "review").unwrap();
    review.agents.push(RecipeAgent {
        model: Some("opus".into()),
        prompt: Some(own.clone()),
        ..RecipeAgent::default()
    });
    let bot = role_as_bot(&recipe, "review", 1).unwrap();
    assert_eq!(bot.instructions, own);
    assert_eq!(bot.agent.model.as_deref(), Some("opus"));
    assert_eq!(bot.agent.prompt, None);
}

/// Pins the stored form of a recipe: bots share its types.
#[test]
fn a_stored_recipe_loads_and_serializes_as_before() {
    let text = concat!(
        r#"{"roles":[{"id":"review","kind":"review","label":"Review","agents":["#,
        r#"{"backend_id":"codex","model":null,"effort":"high"},"#,
        r#"{"backend_id":null,"model":"opus","effort":null,"prompt":{"skill":null,"#,
        r#""command":"security-review","inline":null,"builtin":null,"append":null}}],"#,
        r#""merge":{"agent":{"backend_id":null,"model":null,"effort":null},"prompt":"#,
        r#"{"skill":null,"command":null,"inline":null,"builtin":"merge-reviews","append":null}},"#,
        r#""prompt":{"skill":null,"command":null,"inline":null,"builtin":"reviewer","append":null},"#,
        r#""permission":"","timeout_minutes":20,"fallback":[],"use_when":"Always"}],"guidance":"g"}"#,
    );
    let recipe: Recipe = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&recipe).unwrap(), text);
}

#[test]
fn every_bot_a_builtin_workflow_names_is_a_builtin_that_can_run() {
    use crate::workflow::format::Step;

    let db = Database::open_in_memory().unwrap();
    let listed = effective::list(&db, None).unwrap().bots;
    let mut named = BTreeSet::new();
    for workflow in crate::workflow::catalog::builtin_workflows() {
        for step in workflow.steps.into_values() {
            if let Step::Agents(step) = step {
                named.extend(step.agents);
            }
        }
    }
    assert!(named.contains(builtin::IMPLEMENTER), "{named:?}");
    for handle in named {
        let bot = listed.iter().find(|b| b.entry.handle == handle);
        assert!(
            bot.is_some_and(|b| b.source == BotSource::Builtin && b.access.is_some()),
            "{handle} is not a built-in bot that can run"
        );
    }
}
