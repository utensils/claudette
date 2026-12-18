//! Lease policy over the raw `factory_leases` rows: which leases a run
//! needs, and how their resource keys are built. Acquisition and release are
//! all-or-none inside `Database::plan_factory_run`, `start_factory_run` and
//! `settle_factory_run`.
//!
//! - `task` (resource: task id): implement and fix runs, so one implementer
//!   works a task at a time.
//! - `workspace` (resource: workspace id): implement and fix runs. Taken at
//!   plan time when the task already has a workspace (a fix round), else when
//!   the run starts in its new workspace.
//! - `hot_file` (resource: `<repository_id>:<normalized path>`): implement
//!   and fix runs, one per path in the task's `hot_files`.
//!
//! Review and merge-review runs take no leases: several reviewers share the
//! worker's workspace and must not block each other. The lead takes none.
//! Every lease is released when its run settles.

use crate::model::{FactoryTask, LeaseKind, RoleKind};

use super::{FactoryError, Result};

/// Whether a role kind edits the task's worktree and so takes leases and a
/// worker slot.
pub fn is_worker_kind(kind: RoleKind) -> bool {
    matches!(kind, RoleKind::Implement | RoleKind::Fix)
}

/// Normalize a repo-relative path: `\` becomes `/`, `.` segments, empty
/// segments and a leading `./` are dropped, and `..` is resolved. Absolute
/// paths, drive letters and paths that climb out of the repository are
/// rejected. Case is kept.
pub fn normalize_repo_path(path: &str) -> Result<String> {
    let unified = path.trim().replace('\\', "/");
    let invalid = |why: &str| FactoryError::Invalid(format!("hot file {path:?}: {why}"));
    if unified.is_empty() {
        return Err(invalid("empty path"));
    }
    if unified.starts_with('/') {
        return Err(invalid("must be relative to the repository root"));
    }
    let bytes = unified.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(invalid("must be relative to the repository root"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for segment in unified.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(invalid("climbs out of the repository"));
                }
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        return Err(invalid("names the repository root"));
    }
    Ok(parts.join("/"))
}

/// The `hot_file` lease resource for a path. `case_insensitive` (the
/// repository is on a case-insensitive filesystem) lowercases the path so
/// `Src/A.rs` and `src/a.rs` collide; the repository id is never changed.
pub fn hot_file_resource(
    repository_id: &str,
    path: &str,
    case_insensitive: bool,
) -> Result<String> {
    let normalized = normalize_repo_path(path)?;
    let key = if case_insensitive {
        normalized.to_lowercase()
    } else {
        normalized
    };
    Ok(format!("{repository_id}:{key}"))
}

/// The leases a run of `kind` on `task` takes when it is planned, deduped,
/// in a stable order (task, workspace, hot files).
pub fn required_leases(
    kind: RoleKind,
    task: Option<&FactoryTask>,
    repository_id: &str,
    case_insensitive: bool,
) -> Result<Vec<(LeaseKind, String)>> {
    let Some(task) = task.filter(|_| is_worker_kind(kind)) else {
        return Ok(Vec::new());
    };
    let mut leases = vec![(LeaseKind::Task, task.id.clone())];
    if let Some(ws) = &task.workspace_id {
        leases.push((LeaseKind::Workspace, ws.clone()));
    }
    for path in &task.hot_files {
        let lease = (
            LeaseKind::HotFile,
            hot_file_resource(repository_id, path, case_insensitive)?,
        );
        if !leases.contains(&lease) {
            leases.push(lease);
        }
    }
    Ok(leases)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TaskRisk, TaskStage};

    #[test]
    fn paths_normalize_to_one_repo_relative_form() {
        for (input, want) in [
            ("src/lib.rs", "src/lib.rs"),
            ("./src/lib.rs", "src/lib.rs"),
            ("src//db/./mod.rs", "src/db/mod.rs"),
            ("src\\db\\mod.rs", "src/db/mod.rs"),
            ("src/ui/../lib.rs", "src/lib.rs"),
            ("  src/dir/ ", "src/dir"),
            ("Src/Lib.rs", "Src/Lib.rs"),
        ] {
            assert_eq!(normalize_repo_path(input).unwrap(), want, "{input}");
        }
    }

    #[test]
    fn paths_outside_the_repository_are_rejected() {
        for input in [
            "",
            "  ",
            "/etc/passwd",
            "C:\\x.rs",
            "c:/x.rs",
            "../x",
            "a/../../x",
            ".",
            "./",
        ] {
            assert!(
                matches!(normalize_repo_path(input), Err(FactoryError::Invalid(_))),
                "{input:?} should be rejected"
            );
        }
    }

    #[test]
    fn hot_file_keys_are_per_repository_and_fold_case_only_when_asked() {
        assert_eq!(
            hot_file_resource("r1", "./Src/Lib.rs", false).unwrap(),
            "r1:Src/Lib.rs"
        );
        assert_eq!(
            hot_file_resource("R1", "./Src/Lib.rs", true).unwrap(),
            "R1:src/lib.rs"
        );
    }

    fn task(workspace: Option<&str>, hot: &[&str]) -> FactoryTask {
        FactoryTask {
            id: "t1".into(),
            factory_id: "f1".into(),
            title: "t".into(),
            spec: String::new(),
            acceptance: vec![],
            out_of_scope: String::new(),
            stage: TaskStage::InFlight,
            blocked_reason: None,
            risk: TaskRisk::Routine,
            depends_on: vec![],
            hot_files: hot.iter().map(|s| s.to_string()).collect(),
            workspace_id: workspace.map(Into::into),
            issue_number: None,
            issue_url: None,
            pr_number: None,
            pr_url: None,
            implement_role: None,
            review_role: None,
            sort_order: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn worker_runs_take_task_workspace_and_deduped_hot_file_leases() {
        let t = task(Some("w2"), &["src/a.rs", "./src/a.rs", "SRC/A.rs"]);
        assert_eq!(
            required_leases(RoleKind::Fix, Some(&t), "r1", true).unwrap(),
            vec![
                (LeaseKind::Task, "t1".to_string()),
                (LeaseKind::Workspace, "w2".to_string()),
                (LeaseKind::HotFile, "r1:src/a.rs".to_string()),
            ]
        );
        let t = task(None, &["src/a.rs"]);
        assert_eq!(
            required_leases(RoleKind::Implement, Some(&t), "r1", false).unwrap(),
            vec![
                (LeaseKind::Task, "t1".to_string()),
                (LeaseKind::HotFile, "r1:src/a.rs".to_string()),
            ]
        );
    }

    #[test]
    fn reviews_and_the_lead_take_no_leases() {
        let t = task(Some("w2"), &["src/a.rs"]);
        for kind in [RoleKind::Review, RoleKind::MergeReview, RoleKind::Lead] {
            assert!(
                required_leases(kind, Some(&t), "r1", false)
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
