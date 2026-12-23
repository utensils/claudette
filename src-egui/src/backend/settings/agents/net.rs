//! The Agents settings actions that leave the process: backend Test /
//! Refresh models, the Claude / Codex / Antigravity sign-ins and the
//! repository MCP Detect / Refresh / Reconnect.

use claudette::agent_backend::AgentBackendConfig;
use claudette::db::Database;
use claudette::mcp::McpServer;
use claudette::mcp_supervisor::McpStatusSnapshot;

use super::ops::RepositoryMcpServer;

use super::auth::{self, ClaudeAuthStatus, CliLogin, LoginEvent};
use super::backends::{self, SECRET_BUCKET};
use super::discovery;
use super::mcp;
use crate::backend::{Worker, with_db};

#[derive(Debug, Clone)]
pub enum NetCmd {
    /// Persist the card (and a typed key), then `test_agent_backend`.
    TestBackend {
        draft: Box<AgentBackendConfig>,
        secret: Option<String>,
    },
    /// Persist the card, then `refresh_agent_backend_models`.
    RefreshBackend {
        draft: Box<AgentBackendConfig>,
        secret: Option<String>,
    },
    CliLogin {
        which: CliLogin,
        /// The workspace whose environment the CLI signs in under.
        workspace: Option<String>,
    },
    /// `account_id: None` is the system login.
    ClaudeStatus {
        account_id: Option<String>,
        validate: bool,
    },
    ClaudeLogin {
        account_id: Option<String>,
        /// Settings names the account directly. A chat must recheck its assignment.
        workspace: Option<String>,
    },
    ClaudeCancel,
    ClaudeSubmitCode(String),
    DetectMcps(String),
    /// Re-detect on workspace selection, then validate.
    FollowMcps(String),
    SaveMcps {
        repo_id: String,
        servers: Vec<McpServer>,
    },
    /// Validate only the current selection (Refresh).
    ValidateMcps(String),
    ReconnectMcp {
        repo_id: String,
        name: String,
    },
}

#[derive(Debug, Clone)]
pub enum NetUpdate {
    /// `Ok((status, reloaded list))`. A refused key is `ok: false`.
    Tested {
        id: String,
        result: Result<(discovery::Status, Option<Vec<AgentBackendConfig>>), String>,
    },
    Refreshed {
        id: String,
        result: Result<Vec<AgentBackendConfig>, String>,
    },
    CliLogin {
        which: CliLogin,
        result: Result<(), String>,
    },
    ClaudeStatus {
        account_id: Option<String>,
        result: Result<ClaudeAuthStatus, String>,
    },
    ClaudeLogin {
        account_id: Option<String>,
        event: LoginEvent,
    },
    McpCandidates {
        repo_id: String,
        result: Result<Vec<McpServer>, String>,
    },
    /// Detected on selecting a workspace, or on opening the `+` menu.
    McpRows {
        repo_id: String,
        rows: Vec<RepositoryMcpServer>,
    },
    McpSaved {
        repo_id: String,
        rows: Vec<claudette::db::RepositoryMcpServer>,
    },
    McpStatus {
        repo_id: String,
        snapshot: McpStatusSnapshot,
    },
    McpToggled {
        repo_id: String,
        name: String,
        result: Result<(bool, Option<McpStatusSnapshot>, Option<String>), String>,
    },
    McpError {
        repo_id: String,
        error: String,
    },
}

fn emit(w: &Worker, u: NetUpdate) {
    super::emit(w, super::Update::Net(Box::new(u)));
}

/// Mark an MCP server failed when a tool result says it is unreachable.
pub(in crate::backend) async fn tool_failed(
    w: &Worker,
    repo_id: &str,
    tool: &str,
    result: &serde_json::Value,
) {
    use claudette::mcp_supervisor::{extract_mcp_server_name, is_terminal_mcp_error};
    let Some(server) = extract_mcp_server_name(tool) else {
        return;
    };
    let error = result.to_string();
    if is_terminal_mcp_error(&error)
        && let Some(snapshot) = super::mcp::report_failure(repo_id, server, &error).await
    {
        emit(
            w,
            NetUpdate::McpStatus {
                repo_id: repo_id.to_owned(),
                snapshot,
            },
        );
    }
}

fn load_secret(id: &str) -> Option<String> {
    claudette::plugin::load_secure_secret(SECRET_BUCKET, id)
        .ok()
        .flatten()
}

/// Save the typed key and the card, so Test / Refresh run on what the
/// user sees (`persistCurrentDraft`).
async fn persist(
    w: &Worker,
    draft: AgentBackendConfig,
    secret: Option<String>,
) -> Result<AgentBackendConfig, String> {
    if let Some(value) = secret.filter(|s| !s.is_empty()) {
        let id = draft.id.clone();
        crate::backend::blocking(move || {
            claudette::plugin::save_secure_secret(SECRET_BUCKET, &id, &value)
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    let id = draft.id.clone();
    let list = with_db(w, move |db| backends::save(db, draft, &super::has_secret)).await?;
    list.into_iter()
        .find(|b| b.id == id)
        .ok_or_else(|| format!("Unknown backend `{id}`"))
}

/// Whether a backend has a stored key (the keychain; tests inject one).
pub type HasSecret = fn(&str) -> bool;

/// `refresh_agent_backend_models` on a saved backend.
pub async fn refresh(
    db_path: &std::path::Path,
    backend_id: &str,
    secret: Option<&str>,
    has_secret: HasSecret,
) -> Result<Vec<AgentBackendConfig>, String> {
    let path = db_path.to_path_buf();
    let id = backend_id.to_string();
    let mut list = load_list(&path, has_secret)?;
    let idx = list
        .iter()
        .position(|b| b.id == id)
        .ok_or_else(|| format!("Unknown backend `{id}`"))?;
    {
        let db = Database::open(&path).map_err(|e| e.to_string())?;
        backends::ensure_allowed(&db, &list[idx])?;
    }
    let found = discovery::discover_models(&list[idx], secret).await?;
    discovery::apply_discovered_models(&mut list[idx], found);
    discovery::refresh_detected_api_protocol(&mut list[idx], secret).await;
    save_list(&path, &list, has_secret)
}

/// `test_agent_backend` on a saved backend.
pub async fn test(
    db_path: &std::path::Path,
    backend_id: &str,
    secret: Option<&str>,
    has_secret: HasSecret,
) -> Result<(discovery::Status, Option<Vec<AgentBackendConfig>>), String> {
    let path = db_path.to_path_buf();
    let mut list = load_list(&path, has_secret)?;
    let idx = list
        .iter()
        .position(|b| b.id == backend_id)
        .ok_or_else(|| format!("Unknown backend `{backend_id}`"))?;
    {
        let db = Database::open(&path).map_err(|e| e.to_string())?;
        backends::ensure_allowed(&db, &list[idx])?;
    }
    let mut status = discovery::test_connectivity(&list[idx], secret).await?;
    if !(status.ok && list[idx].model_discovery) {
        return Ok((status, None));
    }
    let found = discovery::discover_models(&list[idx], secret).await?;
    discovery::apply_discovered_models(&mut list[idx], found);
    if discovery::refresh_detected_api_protocol(&mut list[idx], secret).await {
        // Listing models is often public; the endpoint's refusal is what
        // says the key is wrong.
        status.ok = false;
        status.message = format!(
            "{} rejected the API key. Check the key and test again.",
            list[idx].label
        );
    }
    let saved = save_list(&path, &list, has_secret)?;
    Ok((status, Some(saved)))
}

fn load_list(
    path: &std::path::Path,
    has_secret: HasSecret,
) -> Result<Vec<AgentBackendConfig>, String> {
    let db = Database::open(path).map_err(|e| e.to_string())?;
    Ok(backends::load(&db, &has_secret)?.backends)
}

fn save_list(
    path: &std::path::Path,
    list: &[AgentBackendConfig],
    has_secret: HasSecret,
) -> Result<Vec<AgentBackendConfig>, String> {
    let db = Database::open(path).map_err(|e| e.to_string())?;
    backends::save_all(&db, list)?;
    Ok(backends::load(&db, &has_secret)?.backends)
}

pub async fn dispatch(w: &Worker, cmd: NetCmd) {
    match cmd {
        NetCmd::TestBackend { draft, secret } => {
            let id = draft.id.clone();
            let result = match persist(w, *draft, secret).await {
                Ok(b) => {
                    let secret = crate::backend::blocking(move || load_secret(&b.id))
                        .await
                        .ok()
                        .flatten();
                    test(&w.db_path, &id, secret.as_deref(), super::has_secret).await
                }
                Err(e) => Err(e),
            };
            emit(w, NetUpdate::Tested { id, result });
            super::refresh_backends(w).await;
        }
        NetCmd::RefreshBackend { draft, secret } => {
            let id = draft.id.clone();
            let result = match persist(w, *draft, secret).await {
                Ok(b) => {
                    let secret = crate::backend::blocking(move || load_secret(&b.id))
                        .await
                        .ok()
                        .flatten();
                    refresh(&w.db_path, &id, secret.as_deref(), super::has_secret).await
                }
                Err(e) => Err(e),
            };
            emit(w, NetUpdate::Refreshed { id, result });
            super::refresh_backends(w).await;
        }
        NetCmd::CliLogin { which, workspace } => {
            let result = auth::cli_login(w, which, workspace.as_deref()).await;
            emit(w, NetUpdate::CliLogin { which, result });
        }
        NetCmd::ClaudeStatus {
            account_id,
            validate,
        } => {
            let result = auth::status(account_id.as_deref(), validate).await;
            emit(w, NetUpdate::ClaudeStatus { account_id, result });
        }
        NetCmd::ClaudeLogin {
            account_id,
            workspace,
        } => {
            if let Some(workspace) = workspace {
                let expected = account_id.clone();
                if let Err(e) = with_db(w, move |db| {
                    super::accounts::verify_login(db, &workspace, expected.as_deref())
                })
                .await
                {
                    emit(
                        w,
                        NetUpdate::ClaudeLogin {
                            account_id,
                            event: LoginEvent::Done(Err(e)),
                        },
                    );
                    return;
                }
            }
            let w2 = w.clone();
            let id = account_id.clone();
            let started = auth::login(account_id.clone(), move |event| {
                if let LoginEvent::Done(Ok(s)) = &event {
                    emit(
                        &w2,
                        NetUpdate::ClaudeStatus {
                            account_id: id.clone(),
                            result: Ok(s.clone()),
                        },
                    );
                }
                emit(
                    &w2,
                    NetUpdate::ClaudeLogin {
                        account_id: id.clone(),
                        event,
                    },
                );
            })
            .await;
            if let Err(e) = started {
                emit(
                    w,
                    NetUpdate::ClaudeLogin {
                        account_id,
                        event: LoginEvent::Done(Err(e)),
                    },
                );
            }
        }
        NetCmd::ClaudeCancel => auth::cancel(),
        NetCmd::ClaudeSubmitCode(code) => {
            if let Err(e) = auth::submit_code(&code).await {
                w.emitter.toast(crate::backend::ToastKind::Error, e);
            }
        }
        NetCmd::DetectMcps(repo_id) => {
            let rid = repo_id.clone();
            let result = with_db(w, move |db| mcp::detect(db, &rid)).await;
            emit(w, NetUpdate::McpCandidates { repo_id, result });
        }
        NetCmd::FollowMcps(repo_id) => {
            let rid = repo_id.clone();
            match with_db(w, move |db| mcp::initial_rows(db, &rid)).await {
                Ok((rows, changed)) => {
                    let found = repo_id.clone();
                    emit(
                        w,
                        NetUpdate::McpRows {
                            repo_id: found,
                            rows,
                        },
                    );
                    if changed && let Err(e) = mcp::invalidate(w, Some(&repo_id), None).await {
                        tracing::warn!(target: "claudette::mcp", error = %e, "stale agents not marked");
                    }
                    validate(w, repo_id).await;
                }
                Err(error) => {
                    tracing::warn!(target: "claudette::mcp", %error, "MCP detection failed")
                }
            }
        }
        NetCmd::SaveMcps { repo_id, servers } => {
            let rid = repo_id.clone();
            let result = async {
                let rows = with_db(w, move |db| {
                    mcp::save(db, &rid, servers)?;
                    super::ops::repo_mcps(db, &rid)
                })
                .await?;
                mcp::invalidate(w, Some(&repo_id), None).await?;
                Ok(rows)
            }
            .await;
            match result {
                Ok(rows) => {
                    // Close the picker as soon as the selection is durable. Probing a
                    // remote server can take seconds and need not reload Git settings.
                    emit(
                        w,
                        NetUpdate::McpSaved {
                            repo_id: repo_id.clone(),
                            rows: rows.clone(),
                        },
                    );
                    let snapshot = mcp::validate(&repo_id, &rows).await;
                    emit(w, NetUpdate::McpStatus { repo_id, snapshot });
                }
                Err(error) => emit(w, NetUpdate::McpError { repo_id, error }),
            }
        }
        NetCmd::ValidateMcps(repo_id) => validate(w, repo_id).await,
        NetCmd::ReconnectMcp { repo_id, name } => {
            if let Err(e) = mcp::reconnect(&repo_id, &name).await {
                emit(
                    w,
                    NetUpdate::McpError {
                        repo_id: repo_id.clone(),
                        error: e,
                    },
                );
            }
            if let Some(snapshot) = mcp::snapshot(&repo_id).await {
                emit(w, NetUpdate::McpStatus { repo_id, snapshot });
            }
        }
    }
}

async fn validate(w: &Worker, repo_id: String) {
    let rid = repo_id.clone();
    match with_db(w, move |db| super::ops::repo_mcps(db, &rid)).await {
        Ok(rows) => {
            let snapshot = mcp::validate(&repo_id, &rows).await;
            emit(w, NetUpdate::McpStatus { repo_id, snapshot });
        }
        Err(e) => emit(
            w,
            NetUpdate::McpError {
                repo_id: repo_id.clone(),
                error: e,
            },
        ),
    }
}

pub(super) async fn toggle(w: &Worker, repo_id: String, id: String, name: String, enabled: bool) {
    let (repo, server) = (repo_id.clone(), name.clone());
    let result = async {
        let warning = with_db(w, move |db| mcp::toggle(db, &repo, &id, &server, enabled)).await?;
        mcp::set_enabled(&repo_id, &name, enabled).await;
        mcp::invalidate(w, Some(&repo_id), None).await?;
        Ok((enabled, mcp::snapshot(&repo_id).await, warning))
    }
    .await;
    emit(
        w,
        NetUpdate::McpToggled {
            repo_id,
            name,
            result,
        },
    );
}
