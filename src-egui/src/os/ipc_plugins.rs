//! `plugin.list`, `plugin.invoke` and `scm.detect_provider` over the CLI
//! socket. The plugin registry is the one
//! the SCM panel builds (`terminal::launch::plugin_registry`), hydrated from
//! `app_settings` so Settings toggles apply to the next call.

use std::path::Path;

use claudette::code_trust::in_use::in_use;
use claudette::db::Database;
use claudette::plugin_runtime::host_api::WorkspaceInfo;
use claudette::scm::detect;
use serde_json::{Value, json};

use super::ipc::{Ctx, db, need_string};

pub const METHODS: &[&str] = &["plugin.list", "plugin.invoke", "scm.detect_provider"];

pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match method {
        "plugin.list" => list(ctx).await,
        "plugin.invoke" => invoke(ctx, p).await,
        "scm.detect_provider" => detect_provider(ctx, p).await,
        _ => return None,
    })
}

async fn list(ctx: &Ctx) -> Result<Value, String> {
    db(ctx, |db| {
        let registry = crate::terminal::launch::plugin_registry(Some(db));
        let mut out: Vec<Value> = registry
            .plugins
            .values()
            .map(|p| {
                json!({
                    "name": p.manifest.name,
                    "display_name": p.manifest.display_name,
                    "version": p.manifest.version,
                    "description": p.manifest.description,
                    "kind": p.manifest.kind,
                    "operations": p.manifest.operations,
                    "remote_patterns": p.manifest.remote_patterns,
                    "required_clis": p.manifest.required_clis,
                    "cli_available": p.cli_available,
                    "enabled": !registry.is_disabled(&p.manifest.name),
                })
            })
            .collect();
        out.sort_by(|a, b| {
            let name = |v: &Value| {
                v.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            name(a).cmp(&name(b))
        });
        Ok(Value::Array(out))
    })
    .await
}

/// The workspace + repository a plugin operation runs against.
fn workspace_info(db: &Database, workspace_id: &str) -> Result<WorkspaceInfo, String> {
    let workspace = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| format!("workspace not found: {workspace_id}"))?;
    let repo = db
        .get_repository(&workspace.repository_id)
        .map_err(|e| e.to_string())?
        .ok_or("repository not found")?;
    Ok(WorkspaceInfo {
        id: workspace.id.clone(),
        name: workspace.name.clone(),
        branch: workspace.branch_name.clone(),
        worktree_path: workspace
            .worktree_path
            .clone()
            .unwrap_or_else(|| repo.path.clone()),
        repo_path: repo.path,
        repo_id: Some(workspace.repository_id.clone()),
        code_trust: Some(claudette::code_trust::for_workspace(db, &workspace.id)),
    })
}

async fn invoke(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let plugin = p
        .get("plugin")
        .and_then(Value::as_str)
        .ok_or("missing plugin")?
        .to_string();
    let operation = p
        .get("operation")
        .and_then(Value::as_str)
        .ok_or("missing operation")?
        .to_string();
    let workspace_id = p
        .get("workspace_id")
        .and_then(Value::as_str)
        .ok_or("missing workspace_id")?
        .to_string();
    let args = p.get("args").cloned().unwrap_or(json!({}));
    let id = workspace_id.clone();
    let worktree = db(ctx, move |db| Ok(workspace_info(db, &id)?.worktree_path)).await?;
    // It may be an env provider, which runs what is in the files. The trust is
    // read after this, and holds until the end.
    let _in_use = in_use(&ctx.worker.db_path, Path::new(&worktree)).await?;
    let (registry, info) = db(ctx, move |db| {
        let info = workspace_info(db, &workspace_id)?;
        Ok((crate::terminal::launch::plugin_registry(Some(db)), info))
    })
    .await?;
    registry
        .call_operation(&plugin, &operation, args, info)
        .await
        .map_err(|e| e.to_string())
}

async fn detect_provider(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let repo_id = need_string(p, "repo_id")?;
    let (manual, repo_path, default_remote) = db(ctx, move |db| {
        let manual = db
            .get_app_setting(&format!("repo:{repo_id}:scm_provider"))
            .map_err(|e| e.to_string())?;
        let repo = db
            .get_repository(&repo_id)
            .map_err(|e| e.to_string())?
            .ok_or("repository not found")?;
        Ok((manual, repo.path, repo.default_remote))
    })
    .await?;
    if let Some(provider) = manual
        && !provider.is_empty()
    {
        return Ok(json!({ "provider": provider, "source": "manual" }));
    }
    let remote_url = claudette::git::get_remote_url(&repo_path, default_remote.as_deref())
        .await
        .ok();
    let detected = match remote_url {
        Some(url) => {
            let registry = db(ctx, |db| {
                Ok(crate::terminal::launch::plugin_registry(Some(db)))
            })
            .await?;
            detect::detect_provider(&url, &registry.plugins)
        }
        None => None,
    };
    Ok(json!({ "provider": detected, "source": "auto" }))
}
