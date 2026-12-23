//! Model rows for the OS-service tests.

use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};

pub fn workspace(id: &str, repo_id: &str, name: &str) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: repo_id.into(),
        name: name.into(),
        branch_name: format!("claudette/{name}"),
        worktree_path: Some(format!("/tmp/wt/{name}")),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    }
}

pub fn repository(id: &str, name: &str, sort_order: i32) -> Repository {
    Repository {
        id: id.into(),
        path: format!("/src/{name}"),
        name: name.into(),
        path_slug: name.into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: Some("develop".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    }
}
