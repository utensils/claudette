use super::*;
use crate::state::tests_support::{repository, workspace};

fn repo_cmds(s: &mut AppState) -> Vec<RepoCmd> {
    std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Repo(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn found(path: &str, name: &str) -> DiscoveredWorktree {
    DiscoveredWorktree {
        path: path.into(),
        branch_name: format!("feature/{name}"),
        head_sha: "abc".into(),
        suggested_name: name.into(),
        name_valid: true,
        size_bytes: Some(2048),
    }
}

#[test]
fn open_add_opens_the_modal_and_the_folder_picker_once() {
    let mut s = AppState::default();
    apply(&mut s, RepoAction::OpenAdd);
    assert!(s.repo_ops.add.as_ref().unwrap().picking);
    assert!(matches!(
        repo_cmds(&mut s).as_slice(),
        [RepoCmd::PickFolder]
    ));
    apply(&mut s, RepoAction::Browse);
    assert!(repo_cmds(&mut s).is_empty(), "one picker at a time");
}

#[test]
fn a_picked_folder_is_added_right_away() {
    let mut s = AppState::default();
    apply(&mut s, RepoAction::OpenAdd);
    repo_cmds(&mut s);
    apply_update(&mut s, RepoUpdate::Picked(Ok(Some("/src/app".into()))));
    let add = s.repo_ops.add.as_ref().unwrap();
    assert_eq!(add.path, "/src/app");
    assert!(add.submitting);
    assert!(matches!(
        repo_cmds(&mut s).as_slice(),
        [RepoCmd::Add { path }] if path == "/src/app"
    ));
}

#[test]
fn a_cancelled_or_missing_picker_leaves_the_typed_path_route() {
    let mut s = AppState::default();
    apply(&mut s, RepoAction::OpenAdd);
    repo_cmds(&mut s);
    apply_update(&mut s, RepoUpdate::Picked(Ok(None)));
    let add = s.repo_ops.add.as_ref().unwrap();
    assert!(!add.picking && !add.submitting);
    assert!(repo_cmds(&mut s).is_empty());

    apply(&mut s, RepoAction::Browse);
    repo_cmds(&mut s);
    apply_update(&mut s, RepoUpdate::Picked(Err("No folder dialog".into())));
    assert!(
        s.repo_ops.add.as_ref().unwrap().error.as_deref().unwrap()
            == crate::i18n::t("common", "file_picker_unavailable")
    );

    // Typed path: blank is ignored, a path is submitted (trimmed).
    apply(&mut s, RepoAction::SubmitAdd);
    assert!(repo_cmds(&mut s).is_empty());
    s.repo_ops.add.as_mut().unwrap().path = "  ~/src/app ".into();
    apply(&mut s, RepoAction::SubmitAdd);
    assert!(matches!(
        repo_cmds(&mut s).as_slice(),
        [RepoCmd::Add { path }] if path == "~/src/app"
    ));
    // Closing is refused while the add is in flight.
    apply(&mut s, RepoAction::CloseAdd);
    assert!(s.repo_ops.add.is_some());
}

#[test]
fn an_add_error_shows_in_the_modal() {
    let mut s = AppState::default();
    s.repo_ops.add = Some(AddRepo {
        path: "/x".into(),
        submitting: true,
        ..AddRepo::default()
    });
    apply_update(
        &mut s,
        RepoUpdate::Added(Err("This repository is already in Claudette.".into())),
    );
    let add = s.repo_ops.add.as_ref().unwrap();
    assert!(!add.submitting);
    assert_eq!(
        add.error.as_deref(),
        Some("This repository is already in Claudette.")
    );
    apply(&mut s, RepoAction::CloseAdd);
    assert!(s.repo_ops.add.is_none());
}

#[test]
fn added_repo_shows_at_once_and_offers_its_worktrees() {
    let mut s = AppState::default();
    s.repo_ops.add = Some(AddRepo::default());
    s.collapsed_repos.insert("r1".into());
    apply_update(&mut s, RepoUpdate::Added(Ok(Box::new(repository("r1")))));
    assert!(s.repo_ops.add.is_none());
    assert_eq!(s.repos.len(), 1);
    assert!(!s.collapsed_repos.contains("r1"));
    assert!(s.left_open);
    let d = s.repo_ops.import.as_ref().expect("import dialog");
    assert!(d.onboarding);
    assert_eq!(d.rows, None, "scanning");
    assert!(matches!(
        repo_cmds(&mut s).as_slice(),
        [RepoCmd::Discover { repo_id }] if repo_id == "r1"
    ));
    // Nothing to import after adding: the dialog closes quietly.
    apply_update(
        &mut s,
        RepoUpdate::Discovered {
            repo_id: "r1".into(),
            result: Ok(Vec::new()),
        },
    );
    assert!(s.repo_ops.import.is_none());
}

#[test]
fn settings_discovery_shows_an_empty_result() {
    let mut s = AppState::default();
    s.repos.push(repository("r1"));
    apply(&mut s, RepoAction::Discover("r1".into()));
    apply_update(
        &mut s,
        RepoUpdate::Discovered {
            repo_id: "r1".into(),
            result: Ok(Vec::new()),
        },
    );
    assert_eq!(s.repo_ops.import.as_ref().unwrap().rows, Some(Vec::new()));
    // A stale answer for another repository is ignored.
    apply_update(
        &mut s,
        RepoUpdate::Discovered {
            repo_id: "r2".into(),
            result: Ok(vec![found("/w/a", "a")]),
        },
    );
    assert_eq!(s.repo_ops.import.as_ref().unwrap().rows, Some(Vec::new()));
}

#[test]
fn import_selects_everything_and_blocks_invalid_names() {
    let mut s = AppState::default();
    s.repos.push(repository("r1"));
    apply(&mut s, RepoAction::Discover("r1".into()));
    repo_cmds(&mut s);
    apply_update(
        &mut s,
        RepoUpdate::Discovered {
            repo_id: "r1".into(),
            result: Ok(vec![found("/w/a", "a"), found("/w/b", "b")]),
        },
    );
    let d = s.repo_ops.import.as_mut().unwrap();
    assert_eq!(d.selected.len(), 2);
    d.rows.as_mut().unwrap()[1].name = "bad name".into();
    assert!(!d.names_valid());
    apply(&mut s, RepoAction::ImportSelected);
    assert!(repo_cmds(&mut s).is_empty());

    // Unselecting the bad row unblocks it.
    apply(&mut s, RepoAction::ToggleImport("/w/b".into()));
    apply(&mut s, RepoAction::ImportSelected);
    match repo_cmds(&mut s).as_slice() {
        [RepoCmd::Import { repo_id, imports }] => {
            assert_eq!(repo_id, "r1");
            assert_eq!(
                imports,
                &[WorktreeImport {
                    path: "/w/a".into(),
                    branch_name: "feature/a".into(),
                    name: "a".into(),
                }]
            );
        }
        other => panic!("expected one import, got {other:?}"),
    }
    assert!(s.repo_ops.import.as_ref().unwrap().importing);
    apply(&mut s, RepoAction::CloseImport);
    assert!(s.repo_ops.import.is_some(), "no closing mid-import");

    let mut imported = workspace("a");
    imported.repository_id = "r1".into();
    apply_update(
        &mut s,
        RepoUpdate::Imported {
            repo_id: "r1".into(),
            result: Ok(vec![imported]),
        },
    );
    assert!(s.repo_ops.import.is_none());
    assert_eq!(s.workspaces.len(), 1);
}

#[test]
fn import_failure_keeps_the_dialog_with_the_error() {
    let mut s = AppState::default();
    s.repo_ops.import = Some(ImportDialog {
        repo_id: "r1".into(),
        rows: Some(Vec::new()),
        importing: true,
        ..ImportDialog::default()
    });
    apply_update(
        &mut s,
        RepoUpdate::Imported {
            repo_id: "r1".into(),
            result: Err("Workspace name 'a' is already in use".into()),
        },
    );
    let d = s.repo_ops.import.as_ref().unwrap();
    assert!(!d.importing);
    assert!(d.error.as_deref().unwrap().contains("already in use"));
}

#[test]
fn remove_asks_with_the_workspace_counts() {
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    s.workspaces.push(workspace("a"));
    let mut archived = workspace("b");
    archived.status = WorkspaceStatus::Archived;
    s.workspaces.push(archived);
    apply(&mut s, RepoAction::AskRemove("r".into()));
    let c = s.confirm.as_ref().expect("confirmation");
    assert_eq!(c.title, t("modals", "remove_repo_title"));
    assert!(c.body.contains("r-name"));
    assert!(!c.body.contains("<strong>"));
    assert!(c.body.contains(t("modals", "remove_repo_workspaces")));
    assert!(matches!(&c.action, Action::Repo(RepoAction::Remove(id)) if id == "r"));
    assert!(!remove_body("x", 0, 0).contains('\n'));
}

#[test]
fn removed_repo_takes_its_workspaces_and_settings_page_with_it() {
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    s.repos.push(repository("keep"));
    s.workspaces.push(workspace("a"));
    let mut other = workspace("o");
    other.repository_id = "keep".into();
    s.workspaces.push(other);
    s.selected_workspace = Some("a".into());
    s.settings_ui.section = "repo:r".into();
    apply(&mut s, RepoAction::Remove("r".into()));
    apply(&mut s, RepoAction::Remove("r".into()));
    assert_eq!(repo_cmds(&mut s).len(), 1, "one removal in flight");
    assert!(s.repo_ops.removing.contains("r"));

    apply_update(
        &mut s,
        RepoUpdate::Removed {
            repo_id: "r".into(),
            result: Ok(vec!["a".into()]),
        },
    );
    assert!(s.repo_ops.removing.is_empty());
    assert_eq!(
        s.repos.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["keep"]
    );
    assert_eq!(
        s.workspaces
            .iter()
            .map(|w| w.id.as_str())
            .collect::<Vec<_>>(),
        ["o"]
    );
    assert_eq!(s.selected_workspace, None);
    assert_eq!(
        s.settings_ui.section,
        crate::views::settings::DEFAULT_SECTION
    );
}

#[test]
fn a_failed_removal_keeps_the_repository() {
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    s.repo_ops.removing.insert("r".into());
    apply_update(
        &mut s,
        RepoUpdate::Removed {
            repo_id: "r".into(),
            result: Err("busy".into()),
        },
    );
    assert_eq!(s.repos.len(), 1);
    assert!(s.repo_ops.removing.is_empty());
    assert!(!s.toasts.is_empty());
}

#[test]
fn required_inputs_save_updates_the_repository() {
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    let schema = vec![RepositoryInputField::Boolean {
        key: "FLAG".into(),
        label: "FLAG".into(),
        description: None,
        default: Some(false),
        required: true,
    }];
    apply(
        &mut s,
        RepoAction::SaveRequiredInputs {
            repo_id: "r".into(),
            schema: schema.clone(),
        },
    );
    assert!(matches!(
        repo_cmds(&mut s).as_slice(),
        [RepoCmd::SaveRequiredInputs { repo_id, .. }] if repo_id == "r"
    ));
    apply_update(
        &mut s,
        RepoUpdate::RequiredInputsSaved {
            repo_id: "r".into(),
            result: Ok(Some(schema.clone())),
        },
    );
    assert_eq!(s.repos[0].required_inputs, Some(schema));
}

#[test]
fn choosing_a_parent_does_not_open_or_register_a_project() {
    let mut s = AppState::default();
    apply(&mut s, RepoAction::ShowAdd);
    assert!(repo_cmds(&mut s).is_empty());
    let d = s.repo_ops.add.as_mut().unwrap();
    d.path = "/existing".into();
    d.create = true;
    d.name = "Demo".into();
    apply(&mut s, RepoAction::SubmitAdd);
    assert!(repo_cmds(&mut s).is_empty(), "parent is required");
    apply(&mut s, RepoAction::Browse);
    apply(&mut s, RepoAction::SubmitAdd);
    assert!(matches!(
        repo_cmds(&mut s).as_slice(),
        [RepoCmd::PickFolder]
    ));
    apply_update(&mut s, RepoUpdate::Picked(Ok(Some("/parent".into()))));
    assert!(repo_cmds(&mut s).is_empty());
    let d = s.repo_ops.add.as_mut().unwrap();
    assert_eq!(d.path, "/existing");
    assert_eq!(d.parent, "/parent");
    d.name = "  ".into();
    apply(&mut s, RepoAction::SubmitAdd);
    assert!(repo_cmds(&mut s).is_empty(), "name is required");
    s.repo_ops.add.as_mut().unwrap().name = " Demo ".into();
    apply(&mut s, RepoAction::SubmitAdd);
    apply(&mut s, RepoAction::SubmitAdd);
    assert!(
        matches!(repo_cmds(&mut s).as_slice(), [RepoCmd::Initialize {parent, name}]
        if parent == "/parent" && name == "Demo")
    );
    apply_update(&mut s, RepoUpdate::Added(Ok(Box::new(repository("new")))));
    assert_eq!(s.base_branches["new"], "main");
    assert!(s.repo_ops.add.is_none() && s.repo_ops.import.is_none());
    assert!(
        repo_cmds(&mut s).is_empty(),
        "new projects cannot have worktrees"
    );
}

#[test]
fn mcp_selection_waits_for_worktrees_and_keeps_unchecked_rows_off_on_retry() {
    use claudette::mcp::{McpServer, McpSource};
    let mut s = AppState::default();
    apply_update(&mut s, RepoUpdate::Added(Ok(Box::new(repository("r")))));
    let _ = repo_cmds(&mut s);
    let servers = ["first", "second"].map(|name| McpServer {
        name: name.into(),
        config: serde_json::json!({"command": name}),
        source: McpSource::ProjectMcpJson,
    });
    apply_update(
        &mut s,
        RepoUpdate::Suggested {
            repo_id: "r".into(),
            servers: servers.into(),
        },
    );
    apply(&mut s, RepoAction::SaveServers);
    assert!(repo_cmds(&mut s).is_empty());
    apply(&mut s, RepoAction::CloseImport);
    s.repo_ops
        .servers
        .as_mut()
        .unwrap()
        .excluded
        .insert("first".into());
    for _ in 0..2 {
        apply(&mut s, RepoAction::SaveServers);
        apply(&mut s, RepoAction::SaveServers);
        apply(&mut s, RepoAction::CloseServers);
        assert!(
            matches!(repo_cmds(&mut s).as_slice(), [RepoCmd::SaveServers{repo_id,servers}]
            if repo_id=="r" && servers.len()==1 && servers[0].name=="second"
               && servers[0].config["command"]=="second")
        );
        apply_update(
            &mut s,
            RepoUpdate::SavedServers {
                repo_id: "r".into(),
                result: Err("busy".into()),
            },
        );
        let d = s.repo_ops.servers.as_ref().unwrap();
        assert_eq!(d.error.as_deref(), Some("busy"));
        assert!(!d.saving);
    }
    apply(&mut s, RepoAction::CloseServers);
    assert!(s.repo_ops.servers.is_none());
    assert!(repo_cmds(&mut s).is_empty());
}
