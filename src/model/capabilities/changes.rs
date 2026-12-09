//! Changes (A2): commits, checks, PR status and creating a PR.
//!
//! This area's mobile methods and feature strings. Only this area's work
//! edits this file; see the parent module for the checklist. The logic is
//! in [`crate::ops::changes`].
//!
//! | Method | Params | Result |
//! |---|---|---|
//! | `list_workspace_commits` | `workspace_id`, `limit`? (1-500, default 100) | [`crate::ops::changes::WorkspaceCommits`] |
//! | `get_workspace_churn` | `workspace_ids` (1-500) | list of [`crate::ops::changes::WorkspaceChurn`] |
//! | `get_pr_status` | `workspace_id` | [`crate::ops::changes::PrStatus`] |
//! | `create_pull_request` | `workspace_id`, `title`, `body`, `base`, `draft` | [`crate::ops::changes::CreatedPullRequest`] |
//!
//! Pull requests need the desktop's SCM provider plugins, which the
//! headless server does not host, so only the desktop claims them.

use super::{Area, AreaFeature, Hosts, MobileMethod};
use crate::remote_access::Role;
use crate::remote_access::scope::MethodScope;

/// A workspace's commits against its base, with per-commit churn.
pub const COMMIT_LIST: &str = "commit_list";
/// Lines added and removed for many workspaces in one call.
pub const WORKSPACE_CHURN: &str = "workspace_churn";
/// A workspace's pull request and its checks.
pub const PR_STATUS: &str = "pr_status";
/// Open a pull request through the desktop's own flow.
pub const CREATE_PR: &str = "create_pr";

/// This area's declarations, collected through [`super::AREAS`].
pub const AREA: Area = Area {
    name: "changes",
    methods: &[
        MobileMethod {
            name: "list_workspace_commits",
            role: Role::Viewer,
            scope: MethodScope::Workspace,
            hosts: Hosts::Both,
        },
        // A listing: a scoped caller's result keeps only its workspaces'
        // rows (`scope::filter_result`).
        MobileMethod {
            name: "get_workspace_churn",
            role: Role::Viewer,
            scope: MethodScope::Listing,
            hosts: Hosts::Both,
        },
        MobileMethod {
            name: "get_pr_status",
            role: Role::Viewer,
            scope: MethodScope::Workspace,
            hosts: Hosts::DesktopOnly,
        },
        // Outward-facing: publishes the branch for review. Operator, as
        // for creating and archiving workspaces.
        MobileMethod {
            name: "create_pull_request",
            role: Role::Operator,
            scope: MethodScope::Workspace,
            hosts: Hosts::DesktopOnly,
        },
    ],
    features: &[
        AreaFeature {
            name: COMMIT_LIST,
            hosts: Hosts::Both,
        },
        AreaFeature {
            name: WORKSPACE_CHURN,
            hosts: Hosts::Both,
        },
        AreaFeature {
            name: PR_STATUS,
            hosts: Hosts::DesktopOnly,
        },
        AreaFeature {
            name: CREATE_PR,
            hosts: Hosts::DesktopOnly,
        },
    ],
};
