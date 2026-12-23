//! The Agents settings writes against a throwaway SQLite database. The
//! keychain is never touched: `has_secret` is injected as "nothing stored".

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind};
use claudette::db::Database;
use claudette::model::{ClaudeArtifactsMode, Repository, RepositoryClaudeAccounts};

use super::backends;
use super::ops::{self, DocsWrite, PromptFields, RepoFields};

fn no_secret(_: &str) -> bool {
    false
}

struct Fx {
    _dir: tempfile::TempDir,
    db: Database,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("claudette.db")).unwrap();
    Fx { _dir: dir, db }
}

fn repo(db: &Database, id: &str, path: &str) {
    db.insert_repository(&Repository {
        id: id.into(),
        name: "repo".into(),
        path: path.into(),
        path_slug: "repo".into(),
        icon: None,
        created_at: "2026-12-19T00:00:00Z".into(),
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

// ------------------------------------------------------------ backends

#[test]
fn backends_default_list_and_saved_card_round_trip() {
    let f = fx();
    let list = backends::load(&f.db, &no_secret).unwrap();
    let ids: Vec<&str> = list.backends.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(
        ids,
        ["anthropic", "ollama", "openai-api", "codex", "antigravity"]
    );

    let mut ollama = AgentBackendConfig::builtin_ollama();
    ollama.enabled = false;
    ollama.base_url = Some("http://box:11434".into());
    let saved = backends::save(&f.db, ollama, &no_secret).unwrap();
    let o = saved.iter().find(|b| b.id == "ollama").unwrap();
    assert!(!o.enabled);
    assert_eq!(o.base_url.as_deref(), Some("http://box:11434"));
    // Turning an auto-detected backend off records the opt-out.
    assert_eq!(
        f.db.get_app_setting("agent_backend_auto_detect_disabled:ollama")
            .unwrap()
            .as_deref(),
        Some("true")
    );
    let mut on = o.clone();
    on.enabled = true;
    backends::save(&f.db, on, &no_secret).unwrap();
    assert_eq!(
        f.db.get_app_setting("agent_backend_auto_detect_disabled:ollama")
            .unwrap(),
        None
    );
}

#[test]
fn backends_refuse_anthropic_and_gated_codex() {
    let f = fx();
    let err = backends::save(&f.db, AgentBackendConfig::builtin_anthropic(), &no_secret);
    assert!(err.is_err());
    f.db.set_app_setting("codex_enabled", "false").unwrap();
    let err = backends::save(
        &f.db,
        AgentBackendConfig::builtin_codex_native(),
        &no_secret,
    );
    assert!(err.unwrap_err().contains("Codex is disabled"));
    // Codex drops out of the list while gated off.
    let list = backends::load(&f.db, &no_secret).unwrap();
    assert!(list.backends.iter().all(|b| b.id != "codex"));
}

#[test]
fn unknown_kinds_survive_a_save_and_are_reported() {
    let f = fx();
    f.db.set_app_setting(
        backends::SETTINGS_KEY,
        r#"[{"id":"future","label":"Future","kind":"warp_drive"},{"id":"pi","kind":"pi_sdk"}]"#,
    )
    .unwrap();
    let list = backends::load(&f.db, &no_secret).unwrap();
    assert_eq!(list.warnings.len(), 1, "retired kinds warn nothing");
    assert!(list.warnings[0].contains("future"));
    backends::save(&f.db, AgentBackendConfig::builtin_ollama(), &no_secret).unwrap();
    let raw =
        f.db.get_app_setting(backends::SETTINGS_KEY)
            .unwrap()
            .unwrap();
    assert!(raw.contains("warp_drive"), "passthrough kept: {raw}");
    assert!(!raw.contains("pi_sdk"), "retired dropped: {raw}");
    assert!(
        !raw.contains("\"anthropic\""),
        "built-in Claude never stored"
    );
}

#[test]
fn added_endpoint_gets_host_label_and_can_be_deleted() {
    let f = fx();
    f.db.set_app_setting(
        &claudette::agent::workspace_naming_model_setting_key("endpoint-openrouter-ai"),
        "x",
    )
    .unwrap();
    let mut e = AgentBackendConfig::builtin_openai_api();
    e.id = "endpoint-openrouter-ai".into();
    e.base_url = Some("https://openrouter.ai/api/v1".into());
    let saved = backends::save(&f.db, e, &no_secret).unwrap();
    let got = saved
        .iter()
        .find(|b| b.id == "endpoint-openrouter-ai")
        .unwrap();
    assert_eq!(got.label, "openrouter.ai");
    assert_eq!(got.kind, AgentBackendKind::OpenAiApi);
    assert!(got.model_discovery);

    assert!(backends::delete(&f.db, "openai-api", &no_secret).is_err());
    let after = backends::delete(&f.db, "endpoint-openrouter-ai", &no_secret).unwrap();
    assert!(after.iter().all(|b| b.id != "endpoint-openrouter-ai"));
    assert_eq!(
        f.db.get_app_setting("workspace_naming_model:endpoint-openrouter-ai")
            .unwrap(),
        None
    );
}

#[test]
fn custom_acp_is_normalized_on_save() {
    let f = fx();
    let acp = AgentBackendConfig {
        id: "acp-goose".into(),
        label: "Goose".into(),
        kind: AgentBackendKind::CustomAcp,
        command: Some("  goose ".into()),
        args: vec!["acp".into(), " ".into()],
        context_window_default: 0,
        ..AgentBackendConfig::builtin_ollama()
    };
    let saved = backends::save(&f.db, acp, &no_secret).unwrap();
    let g = saved.iter().find(|b| b.id == "acp-goose").unwrap();
    assert_eq!(g.command.as_deref(), Some("goose"));
    assert_eq!(g.args, ["acp"]);
    assert_eq!(g.context_window_default, 64_000);
}

#[test]
fn endpoint_labels_follow_hosts() {
    assert_eq!(backends::endpoint_label(None), "OpenAI API");
    assert_eq!(
        backends::endpoint_label(Some("https://api.openai.com/v1")),
        "OpenAI API"
    );
    assert_eq!(
        backends::endpoint_label(Some("https://api.together.xyz/v1")),
        "together.xyz"
    );
    assert_eq!(
        backends::endpoint_label(Some("http://localhost:8080/v1")),
        "localhost:8080"
    );
    assert_eq!(backends::endpoint_label(Some("not a url")), "OpenAI API");
    assert!(!backends::is_official_openai_base(Some("example.com")));
}

// ------------------------------------------------------- pinned prompts

fn fields(name: &str) -> PromptFields {
    PromptFields {
        display_name: format!("  {name} "),
        prompt: format!("do {name}"),
        plan_mode: Some(true),
        model: Some("sonnet".into()),
        model_provider: Some("anthropic".into()),
        ..Default::default()
    }
}

#[test]
fn pinned_prompts_crud_and_reorder_per_scope() {
    let f = fx();
    repo(&f.db, "r1", "/tmp/nowhere");
    let a = ops::create_pinned(&f.db, None, &fields("A")).unwrap();
    let b = ops::create_pinned(&f.db, None, &fields("B")).unwrap();
    let r = ops::create_pinned(&f.db, Some("r1"), &fields("R")).unwrap();
    assert_eq!(a.display_name, "A", "name trimmed");
    assert_eq!(a.plan_mode, Some(true));
    assert_eq!(a.model.as_deref(), Some("sonnet"));
    assert_eq!(ops::list_pinned(&f.db, None).unwrap().len(), 2);
    assert_eq!(ops::list_pinned(&f.db, Some("r1")).unwrap()[0].id, r.id);

    let mut edit = PromptFields::of(&a);
    edit.auto_send = true;
    edit.model = None;
    let a2 = ops::update_pinned(&f.db, a.id, &edit).unwrap();
    assert!(a2.auto_send);
    assert_eq!(a2.model_provider, None, "provider dropped with the model");

    ops::reorder_pinned(&f.db, None, &[b.id, a.id]).unwrap();
    let order: Vec<i64> = ops::list_pinned(&f.db, None)
        .unwrap()
        .iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(order, [b.id, a.id]);

    ops::delete_pinned(&f.db, b.id).unwrap();
    assert_eq!(ops::list_pinned(&f.db, None).unwrap().len(), 1);
}

// ------------------------------------------------------------ CLI flags

#[test]
fn flags_set_clear_and_repo_override_seeding() {
    let f = fx();
    ops::set_flag(&f.db, None, "--add-dir", true, Some("/x")).unwrap();
    ops::set_flag(&f.db, None, "--verbose", false, None).unwrap();
    let s = ops::flag_state(&f.db, None).unwrap();
    assert_eq!(s.global["--add-dir"].value.as_deref(), Some("/x"));
    assert!(!s.global["--verbose"].enabled);
    assert!(s.repo.is_empty());

    // A new override with no value inherits the global value.
    ops::set_flag(&f.db, Some("r1"), "--add-dir", false, None).unwrap();
    let s = ops::flag_state(&f.db, Some("r1")).unwrap();
    assert_eq!(s.repo["--add-dir"].value.as_deref(), Some("/x"));
    assert!(!s.repo["--add-dir"].enabled);

    ops::clear_flag(&f.db, Some("r1"), "--add-dir").unwrap();
    ops::clear_flag(&f.db, None, "--verbose").unwrap();
    let s = ops::flag_state(&f.db, Some("r1")).unwrap();
    assert!(s.repo.is_empty());
    assert!(!s.global.contains_key("--verbose"));
}

// ------------------------------------------------------------ documents

#[test]
fn documents_writes_go_through_the_core_rules() {
    let f = fx();
    let v = ops::docs_view(&f.db);
    assert!(v.enabled);
    assert_eq!(v.cdn_allowlist, v.default_cdn_allowlist);

    ops::docs_write(&f.db, &DocsWrite::Enabled(false)).unwrap();
    ops::docs_write(
        &f.db,
        &DocsWrite::Cdn(vec!["fonts.example.com".into(), " UNPKG.com ".into()]),
    )
    .unwrap();
    ops::docs_write(&f.db, &DocsWrite::Mode(ClaudeArtifactsMode::ArtifactsOff)).unwrap();
    let v = ops::docs_view(&f.db);
    assert!(!v.enabled);
    assert_eq!(v.cdn_allowlist, ["fonts.example.com", "unpkg.com"]);
    assert_eq!(v.claude_artifacts_mode, ClaudeArtifactsMode::ArtifactsOff);
    assert!(ops::docs_write(&f.db, &DocsWrite::Cdn(vec!["https://x".into()])).is_err());
}

// ----------------------------------------------------------- automation

#[test]
fn routines_list_and_delete() {
    let f = fx();
    repo(&f.db, "r1", "/tmp/nowhere");
    let task =
        f.db.create_agent_wakeup(
            &claudette::scheduling::ScheduleTarget::NewWorkspaceInRepository("r1".into()),
            chrono::Utc::now() + chrono::Duration::hours(1),
            "check in",
            None,
            None,
            None,
        )
        .unwrap();
    let rows = ops::list_tasks(&f.db).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].wakeup);
    assert_eq!(rows[0].prompt, "check in");
    ops::delete_task(&f.db, &task.id).unwrap();
    assert!(ops::list_tasks(&f.db).unwrap().is_empty());
}

// ---------------------------------------------------------- repository

#[test]
fn repository_settings_save_and_blank_branch_means_auto() {
    let f = fx();
    repo(&f.db, "r1", "/tmp/nowhere");
    let saved = ops::save_repo(
        &f.db,
        &RepoFields {
            id: "r1".into(),
            name: "Renamed".into(),
            icon: Some("rocket".into()),
            setup_script: Some("make".into()),
            custom_instructions: Some("be brief".into()),
            setup_script_auto_run: true,
            base_branch: Some("  ".into()),
            default_remote: Some("upstream".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(saved.name, "Renamed");
    assert_eq!(saved.icon.as_deref(), Some("rocket"));
    assert_eq!(saved.setup_script.as_deref(), Some("make"));
    assert!(saved.setup_script_auto_run);
    assert_eq!(saved.base_branch, None);
    assert_eq!(saved.default_remote.as_deref(), Some("upstream"));
    assert_eq!(RepoFields::of(&saved).name, "Renamed");
}

#[test]
fn repository_claude_accounts_assignment_and_rename() {
    let f = fx();
    repo(&f.db, "r1", "/tmp/nowhere");
    f.db.insert_claude_account("acc-1", "Work").unwrap();
    f.db.insert_claude_account("acc-2", "Home").unwrap();
    let got = ops::set_repo_accounts(
        &f.db,
        "r1",
        &RepositoryClaudeAccounts {
            account_ids: vec!["acc-1".into()],
            default_account_id: Some("acc-2".into()),
        },
    )
    .unwrap();
    assert_eq!(got.default_account_id.as_deref(), Some("acc-2"));
    assert!(
        got.account_ids.contains(&"acc-2".to_string()),
        "default enabled"
    );

    ops::rename_account(&f.db, "acc-1", "Office").unwrap();
    let accounts = ops::list_accounts(&f.db).unwrap();
    assert!(accounts.iter().any(|a| a.label == "Office"));
    assert!(ops::rename_account(&f.db, "nope", "X").is_err());
}

#[test]
fn repo_config_reads_the_checked_in_file() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!ops::repo_config(dir.path()).has_config_file);
    std::fs::write(
        dir.path().join(".claudette.json"),
        r#"{"scripts":{"setup":"bun install"},"instructions":"hi"}"#,
    )
    .unwrap();
    let c = ops::repo_config(dir.path());
    assert!(c.has_config_file);
    assert_eq!(c.setup_script.as_deref(), Some("bun install"));
    assert_eq!(c.instructions.as_deref(), Some("hi"));
}

#[test]
fn runtime_harness_pins_clear_and_reject_incompatible_or_gated_backends() {
    use claudette::agent_backend::AgentBackendRuntimeHarness as Harness;
    let f = fx();
    let mut b = AgentBackendConfig::builtin_codex_native();
    let stored = || {
        backends::load(&f.db, &no_secret)
            .unwrap()
            .backends
            .into_iter()
            .find(|b| b.id == "codex")
            .unwrap()
            .runtime_harness
    };
    b.runtime_harness = Some(Harness::CodexAppServer);
    backends::save(&f.db, b.clone(), &no_secret).unwrap();
    assert_eq!(stored(), Some(Harness::CodexAppServer));
    b.runtime_harness = Some(Harness::ClaudeCode);
    assert!(backends::save(&f.db, b.clone(), &no_secret).is_err());
    assert_eq!(stored(), Some(Harness::CodexAppServer));
    b.runtime_harness = None;
    backends::save(&f.db, b.clone(), &no_secret).unwrap();
    assert_eq!(stored(), None);
    f.db.set_app_setting("codex_enabled", "false").unwrap();
    b.runtime_harness = Some(Harness::CodexAppServer);
    assert!(backends::save(&f.db, b, &no_secret).is_err());
}
