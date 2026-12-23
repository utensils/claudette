//! Repository MCP servers (Settings › repository page): Detect (the `McpSelectionModal`
//! candidates and `save_repository_mcps`), Refresh / test
//! (validate the saved selection through the
//! core `McpSupervisor`) and Reconnect.
//!
//! The supervisor is process-wide, shared by every page.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use claudette::db::{Database, RepositoryMcpServer};
use claudette::mcp::{self, McpServer};
use claudette::mcp_supervisor::{McpServerStatus, McpStatusSnapshot, McpSupervisor};

fn supervisor() -> &'static McpSupervisor {
    static S: OnceLock<McpSupervisor> = OnceLock::new();
    S.get_or_init(McpSupervisor::new)
}

/// Drops the supervisor's state for a repository whose last workspace row is
/// gone (archived with its branch, or deleted), as `workspace.rs` did.
pub async fn forget_if_unused(db_path: &std::path::Path, repo_id: &str) {
    let path = db_path.to_path_buf();
    let repo = repo_id.to_string();
    let unused = crate::backend::blocking(move || {
        Database::open(&path)
            .and_then(|db| db.list_workspaces())
            .is_ok_and(|all| all.iter().all(|w| w.repository_id != repo))
    })
    .await;
    if unused.unwrap_or(false) {
        supervisor().remove_repo(repo_id).await;
    }
}

fn source_wire(s: &mcp::McpSource) -> String {
    serde_json::to_string(s)
        .unwrap_or_default()
        .trim_matches('"')
        .to_string()
}

/// The selection list: every detected server, plus saved ones no longer
/// detected (so they can be kept or dropped), detected first.
pub fn candidates(detected: Vec<McpServer>, saved: &[RepositoryMcpServer]) -> Vec<McpServer> {
    let mut out = detected;
    for s in saved {
        if out.iter().any(|d| d.name == s.name) {
            continue;
        }
        let config = serde_json::from_str(&s.config_json).unwrap_or(serde_json::json!({}));
        let source = serde_json::from_value(serde_json::Value::String(s.source.clone()))
            .unwrap_or(mcp::McpSource::UserProjectConfig);
        out.push(McpServer {
            name: s.name.clone(),
            config,
            source,
        });
    }
    out
}

/// `detect_mcp_servers` merged with the saved rows.
pub fn detect(db: &Database, repo_id: &str) -> Result<Vec<McpServer>, String> {
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    let detected = mcp::detect_mcp_servers(Path::new(&repo.path));
    let saved = db
        .list_repository_mcp_servers(repo_id)
        .map_err(|e| e.to_string())?;
    Ok(candidates(detected, &saved))
}

/// Protect the read-modify-write of the shared CLI configuration file and
/// serialize it with selection changes made from another settings page.
static WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn empty_key(repo_id: &str) -> String {
    format!("repo:{repo_id}:mcp:empty_selection")
}

/// Names the user left unchecked, so a later detection does not add them back.
fn removed_key(repo_id: &str) -> String {
    format!("repo:{repo_id}:mcp:removed")
}

fn removed(db: &Database, repo_id: &str) -> Result<Option<Vec<String>>, String> {
    let raw = db
        .get_app_setting(&removed_key(repo_id))
        .map_err(|e| e.to_string())?;
    Ok(raw.and_then(|v| serde_json::from_str(&v).ok()))
}

/// Save exactly the checked names. Unchecking removes the saved row, never
/// the source declaration. Preserve disabled rows and their stable IDs.
pub fn save(db: &Database, repo_id: &str, servers: Vec<McpServer>) -> Result<(), String> {
    let _write = WRITES.lock().unwrap_or_else(|p| p.into_inner());
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    let path = Path::new(&repo.path);
    let disabled = mcp::get_disabled_servers(path);
    let existing = super::ops::repo_mcps(db, repo_id)?;
    let mut unchecked: std::collections::BTreeSet<String> = mcp::detect_mcp_servers(path)
        .into_iter()
        .map(|s| s.name)
        .chain(existing.iter().map(|s| s.name.clone()))
        .chain(removed(db, repo_id)?.unwrap_or_default())
        .collect();
    for s in &servers {
        unchecked.remove(&s.name);
    }
    let rows = merge_detected(repo_id, servers, &existing, &disabled);
    db.replace_repository_mcp_servers(repo_id, &rows)
        .map_err(|e| e.to_string())?;
    let unchecked = serde_json::to_string(&unchecked).map_err(|e| e.to_string())?;
    db.set_app_setting(&removed_key(repo_id), &unchecked)
        .map_err(|e| e.to_string())?;
    if rows.is_empty() {
        db.set_app_setting(&empty_key(repo_id), "true")
    } else {
        db.delete_app_setting(&empty_key(repo_id))
    }
    .map_err(|e| e.to_string())
}

/// The merge `ensure_and_validate_mcps` persists: detected servers, keeping
/// the id and enabled flag of known ones; new ones honour `disabled`.
pub fn merge_detected(
    repo_id: &str,
    detected: Vec<McpServer>,
    existing: &[RepositoryMcpServer],
    disabled: &[String],
) -> Vec<RepositoryMcpServer> {
    let by_name: HashMap<&str, &RepositoryMcpServer> =
        existing.iter().map(|s| (s.name.as_str(), s)).collect();
    detected
        .into_iter()
        .map(|s| {
            let known = by_name.get(s.name.as_str());
            RepositoryMcpServer {
                id: known
                    .map(|e| e.id.clone())
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                repository_id: repo_id.to_string(),
                enabled: known.map_or_else(|| !disabled.contains(&s.name), |e| e.enabled),
                config_json: serde_json::to_string(&s.config).unwrap_or_default(),
                source: source_wire(&s.source),
                name: s.name,
                created_at: String::new(),
            }
        })
        .collect()
}

/// The saved rows, brought up to date with what is declared now. The second
/// result says whether servers came or went, which changes a running agent's
/// tools.
pub fn initial_rows(
    db: &Database,
    repo_id: &str,
) -> Result<(Vec<RepositoryMcpServer>, bool), String> {
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    let path = Path::new(&repo.path);
    // An unmounted or moved checkout must not read as "everything removed".
    if !path.is_dir() {
        return Ok((super::ops::repo_mcps(db, repo_id)?, false));
    }
    let found = mcp::detect_mcp_servers(path);
    follow(db, repo_id, found, &mcp::get_disabled_servers(path))
}

/// `ensure_and_validate_mcps`' replace, less what the user unchecked.
fn follow(
    db: &Database,
    repo_id: &str,
    mut found: Vec<McpServer>,
    disabled: &[String],
) -> Result<(Vec<RepositoryMcpServer>, bool), String> {
    let _write = WRITES.lock().unwrap_or_else(|p| p.into_inner());
    let saved = super::ops::repo_mcps(db, repo_id)?;
    let removed = removed(db, repo_id)?;
    // Emptied before unchecked names were recorded: leave it empty.
    let emptied = db
        .get_app_setting(&empty_key(repo_id))
        .map_err(|e| e.to_string())?
        .as_deref()
        == Some("true");
    if saved.is_empty() && emptied && removed.is_none() {
        return Ok((saved, false));
    }
    let removed = removed.unwrap_or_default();
    found.retain(|s| !removed.contains(&s.name));
    let rows = merge_detected(repo_id, found, &saved, disabled);
    let names = |rows: &[RepositoryMcpServer]| {
        let mut names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
        names.sort();
        names
    };
    let changed = names(&rows) != names(&saved);
    let edited = rows.iter().any(|row| {
        !saved
            .iter()
            .any(|s| s.id == row.id && s.config_json == row.config_json)
    });
    if !changed && !edited {
        return Ok((saved, false));
    }
    db.replace_repository_mcp_servers(repo_id, &rows)
        .map_err(|e| e.to_string())?;
    Ok((super::ops::repo_mcps(db, repo_id)?, changed))
}

pub fn toggle(
    db: &Database,
    repo_id: &str,
    id: &str,
    name: &str,
    enabled: bool,
) -> Result<Option<String>, String> {
    let _write = WRITES.lock().unwrap_or_else(|p| p.into_inner());
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    if !super::ops::repo_mcps(db, repo_id)?
        .iter()
        .any(|r| r.id == id && r.name == name)
    {
        return Err("The server selection changed. Refresh and try again.".into());
    }
    db.set_mcp_server_enabled(id, enabled)
        .map_err(|e| e.to_string())?;
    Ok(mcp::set_server_disabled_in_config(Path::new(&repo.path), name, !enabled).err())
}

/// The supervisor half: (re)initialise from the saved rows and validate
/// the enabled servers (command on `PATH`, or a TCP connect for remotes).
pub async fn validate(repo_id: &str, rows: &[RepositoryMcpServer]) -> McpStatusSnapshot {
    let sup = supervisor();
    sup.init_repo_with_enabled(repo_id, mcp::rows_to_servers(rows))
        .await;
    if !rows.is_empty() {
        sup.validate_servers(repo_id).await;
    }
    sup.get_status(repo_id).await.unwrap_or(McpStatusSnapshot {
        repository_id: repo_id.to_string(),
        servers: Vec::new(),
    })
}

/// `reconnect_mcp_server`.
pub async fn reconnect(repo_id: &str, name: &str) -> Result<McpServerStatus, String> {
    supervisor().reconnect_server(repo_id, name).await
}

/// Keep the supervisor's enabled flag in step with a toggle.
pub async fn set_enabled(repo_id: &str, name: &str, enabled: bool) {
    supervisor()
        .set_server_enabled(repo_id, name, enabled)
        .await;
}

/// An agent's call to `name` failed to reach it: show the server as failed.
pub async fn report_failure(repo_id: &str, name: &str, error: &str) -> Option<McpStatusSnapshot> {
    supervisor().report_tool_failure(repo_id, name, error).await;
    snapshot(repo_id).await
}

/// The last snapshot, if this repository was validated.
pub async fn snapshot(repo_id: &str) -> Option<McpStatusSnapshot> {
    supervisor().get_status(repo_id).await
}

/// `McpSelectionModal` transport badge.
pub fn transport(config: &serde_json::Value) -> String {
    if let Some(url) = config.get("url").and_then(|v| v.as_str()) {
        if url.contains("/sse") || config.get("type").and_then(|v| v.as_str()) == Some("sse") {
            return "sse".into();
        }
        return "http".into();
    }
    if config.get("command").is_some() {
        return "stdio".into();
    }
    config
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string()
}

/// `getConfigSummary`.
pub fn summary(config: &serde_json::Value) -> String {
    if let Some(cmd) = config.get("command").and_then(|v| v.as_str()) {
        let args: Vec<&str> = config
            .get("args")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        return format!("{cmd} {}", args.join(" ")).trim().to_string();
    }
    config
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

/// Defer reloading tools to the normal session-drift check. An active
/// conversation keeps its process until the next safe turn boundary.
pub(crate) async fn invalidate(
    w: &crate::backend::Worker,
    repo: Option<&str>,
    harness: Option<claudette::agent_backend::AgentBackendRuntimeHarness>,
) -> Result<(), String> {
    let workspace_ids = if let Some(repo) = repo {
        let repo = repo.to_owned();
        Some(
            crate::backend::with_db(w, move |db| {
                Ok(db
                    .list_workspaces()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .filter(|ws| ws.repository_id == repo)
                    .map(|ws| ws.id)
                    .collect::<std::collections::HashSet<_>>())
            })
            .await?,
        )
    } else {
        None
    };
    for live in w.runtime.sessions.lock().await.values_mut() {
        if harness.is_none_or(|h| live.sig.harness == h)
            && workspace_ids
                .as_ref()
                .is_none_or(|ids| ids.contains(&live.workspace_id))
        {
            live.mcp_config_dirty = true;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, command: &str) -> McpServer {
        McpServer {
            name: name.into(),
            config: serde_json::json!({ "command": command }),
            source: mcp::McpSource::ProjectMcpJson,
        }
    }

    #[test]
    fn saved_servers_follow_the_declarations_and_keep_choices() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.db")).unwrap();
        db.insert_repository(&crate::state::tests_support::repository("r"))
            .unwrap();
        let first = vec![server("a", "old"), server("gone", "x")];
        let (rows, changed) = follow(&db, "r", first, &[]).unwrap();
        assert!(changed && rows.len() == 2);
        db.set_mcp_server_enabled(&rows[0].id, false).unwrap();
        db.set_app_setting(&removed_key("r"), r#"["unchecked"]"#)
            .unwrap();
        let later = || {
            vec![
                server("a", "new"),
                server("b", "y"),
                server("unchecked", "z"),
            ]
        };
        let (next, changed) = follow(&db, "r", later(), &[]).unwrap();
        assert!(changed);
        let names: Vec<_> = next.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!((&next[0].id, next[0].enabled), (&rows[0].id, false));
        assert!(next[0].config_json.contains("new"));
        assert!(!follow(&db, "r", later(), &[]).unwrap().1);
    }
}
