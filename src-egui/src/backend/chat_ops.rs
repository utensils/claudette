//! Composer-side operations: the model picker's backend list, slash
//! commands, `/add-dir` session directories, pinned-prompt edits, file
//! attachments, session fork and auto-naming.

pub(super) mod continuation;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use claudette::db::Database;
use claudette::slash_commands::SlashCommand;

use super::agent_runtime::{BACKENDS_KEY, BackendGates, load_backends};
use super::{Event, ToastKind, Worker, with_db};

/// A file waiting in the composer to go out with the next turn.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposerAttachment {
    /// Stable across queue edits. Never reuse a preview after removing a draft.
    pub preview_id: uuid::Uuid,
    pub filename: String,
    pub media_type: String,
    pub data: Arc<Vec<u8>>,
    /// UTF-8 text for text files (sent as a text block).
    pub text: Option<String>,
}

impl ComposerAttachment {
    pub fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
    }

    pub fn to_file_attachment(&self) -> claudette::agent::FileAttachment {
        claudette::agent::FileAttachment {
            media_type: self.media_type.clone(),
            data_base64: claudette::base64_encode(&self.data),
            text_content: self.text.clone(),
            filename: Some(self.filename.clone()),
        }
    }
}

/// Both regular and mid-turn sends use the same attachment format. Clone
/// only the Arc handles on the async path and prepare rows on the DB worker.
pub async fn save_prompt(
    w: &Worker,
    msg: &claudette::model::ChatMessage,
    attachments: &[ComposerAttachment],
) -> Result<Vec<claudette::model::AttachmentMeta>, String> {
    let msg = msg.clone();
    let attachments = attachments.to_vec();
    with_db(w, move |db| {
        let rows: Vec<claudette::model::Attachment> = attachments
            .iter()
            .map(|a| claudette::model::Attachment {
                id: uuid::Uuid::new_v4().to_string(),
                message_id: msg.id.clone(),
                filename: a.filename.clone(),
                media_type: a.media_type.clone(),
                data: a.data.as_ref().clone(),
                width: None,
                height: None,
                size_bytes: a.data.len() as i64,
                created_at: chrono::Utc::now().to_rfc3339(),
                origin: claudette::model::AttachmentOrigin::User,
                tool_use_id: None,
            })
            .collect();
        db.insert_message_with_attachments(&msg, &rows)
            .map_err(|e| e.to_string())?;
        Ok(rows
            .iter()
            .map(claudette::model::AttachmentMeta::from)
            .collect())
    })
    .await
}

/// Media type from a file name, or `None` when the kind can't be attached.
pub fn media_type_for(name: &str) -> Option<&'static str> {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    Some(match ext.as_str() {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "csv" => "text/csv",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" | "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "toml" | "yaml"
        | "yml" | "sh" | "nix" | "html" | "css" | "sql" | "c" | "h" | "cpp" | "java" | "rb"
        | "swift" | "kt" | "xml" => "text/plain",
        _ => return None,
    })
}

/// Read files into composer attachments, skipping what can't be attached.
pub async fn read_attachments(paths: Vec<PathBuf>) -> (Vec<ComposerAttachment>, Vec<String>) {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let Some(media) = media_type_for(&name) else {
            skipped.push(format!("{name}: unsupported file type"));
            continue;
        };
        if out.len() >= super::attachments::input::MAX_FILES {
            skipped.push("up to five attachments per message".to_string());
            break;
        }
        let cap = super::attachments::input::file_limit(media) as u64;
        match tokio::fs::metadata(&path).await {
            Ok(m) if !m.is_file() => {
                skipped.push(format!("{name}: expected a file"));
                continue;
            }
            Ok(m) if m.len() > cap => {
                skipped.push(format!("{name}: larger than {} MB", cap / (1024 * 1024)));
                continue;
            }
            Err(e) => {
                skipped.push(format!("{name}: {e}"));
                continue;
            }
            _ => {}
        }
        let result = super::blocking(move || {
            // Check the actual read too, in case the file grew after metadata.
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .and_then(|f| f.take(cap + 1).read_to_end(&mut bytes))
                .map_err(|e| e.to_string())?;
            super::attachments::input::from_file(name, media, bytes)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|f| f);
        match result {
            Ok(file) => out.push(file),
            Err(e) => skipped.push(e),
        }
    }
    (out, skipped)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    Files,
    Folder,
    /// `/add-dir`: several folders, under its own title.
    SessionDirs,
}

/// A native open dialog without a GUI dependency: AppleScript on macOS,
/// zenity (then kdialog, on KDE) on Linux, WinForms through PowerShell on
/// Windows. Returns the chosen paths (empty when cancelled).
pub async fn pick(kind: PickKind) -> Result<Vec<PathBuf>, String> {
    let first = pick_with(kind, false).await;
    match first {
        Err(e) if cfg!(target_os = "linux") => pick_with(kind, true).await.map_err(|_| e),
        other => other,
    }
}

async fn pick_with(kind: PickKind, kdialog: bool) -> Result<Vec<PathBuf>, String> {
    let title = crate::i18n::t("chat", "slash_add_dir_picker_title");
    let dirs_script;
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = claudette::process::command("osascript");
        let script = match kind {
            PickKind::Files => {
                "set f to choose file with multiple selections allowed\nset out to \"\"\nrepeat with i in f\nset out to out & POSIX path of i & linefeed\nend repeat\nreturn out"
            }
            PickKind::Folder => "return POSIX path of (choose folder)",
            PickKind::SessionDirs => {
                let prompt = title.replace('\\', "\\\\").replace('"', "\\\"");
                dirs_script = format!(
                    "set f to choose folder with prompt \"{prompt}\" with multiple selections allowed\nset out to \"\"\nrepeat with i in f\nset out to out & POSIX path of i & linefeed\nend repeat\nreturn out"
                );
                &dirs_script
            }
        };
        c.args(["-e", script]);
        c
    } else if cfg!(windows) {
        let mut c = claudette::process::command("powershell");
        let script = match kind {
            PickKind::Files => {
                "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Multiselect = $true; if ($d.ShowDialog() -eq 'OK') { $d.FileNames -join \"`n\" }"
            }
            PickKind::Folder => {
                "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { $d.SelectedPath }"
            }
            // WinForms picks one folder at a time.
            PickKind::SessionDirs => {
                let prompt = title.replace('\'', "''");
                dirs_script = format!(
                    "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = '{prompt}'; if ($d.ShowDialog() -eq 'OK') {{ $d.SelectedPath }}"
                );
                &dirs_script
            }
        };
        c.args(["-NoProfile", "-STA", "-Command", script]);
        c
    } else if kdialog {
        let mut c = claudette::process::command("kdialog");
        match kind {
            PickKind::Files => {
                c.args(["--getopenfilename", ".", "--multiple", "--separate-output"])
            }
            PickKind::Folder => c.args(["--getexistingdirectory", "."]),
            PickKind::SessionDirs => c.args(["--getexistingdirectory", ".", "--title", title]),
        };
        c
    } else {
        let mut c = claudette::process::command("zenity");
        c.arg("--file-selection");
        match kind {
            PickKind::Files => c.args(["--multiple", "--separator=\n"]),
            PickKind::Folder => c.arg("--directory"),
            PickKind::SessionDirs => c.args([
                "--directory",
                "--multiple",
                "--separator=\n",
                "--title",
                title,
            ]),
        };
        c
    };
    let out = cmd
        .output()
        .await
        .map_err(|e| format!("Could not open the file picker: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if cancelled(std::env::consts::OS, out.status.code(), &stderr) {
            return Ok(Vec::new());
        }
        let why = stderr.lines().map(str::trim).find(|l| !l.is_empty());
        return Err(format!(
            "Could not open the file picker: {}",
            why.map_or_else(|| out.status.to_string(), str::to_string)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect())
}

/// Whether a picker's non-zero exit only means the user closed it.
fn cancelled(os: &str, code: Option<i32>, stderr: &str) -> bool {
    match os {
        // AppleScript's "User canceled" error.
        "macos" => stderr.contains("-128"),
        // The WinForms script exits 0 on cancel.
        "windows" => false,
        // zenity and kdialog exit 1 on cancel, and also without a display.
        _ => {
            code == Some(1)
                && !stderr.contains("cannot open display")
                && !stderr.contains("could not connect to display")
        }
    }
}

pub async fn pick_attachments(w: &Worker, chat_session_id: String) {
    match pick(PickKind::Files).await {
        Ok(paths) if !paths.is_empty() => attach_paths(w, chat_session_id, paths).await,
        Ok(_) => {}
        Err(e) => {
            tracing::warn!(target: "claudette::egui", error = %e, "attachment picker failed");
            w.emitter.toast(
                ToastKind::Error,
                crate::i18n::t("common", "file_picker_unavailable_attachment"),
            );
        }
    }
}

pub async fn attach_paths(w: &Worker, chat_session_id: String, paths: Vec<PathBuf>) {
    let (files, skipped) = read_attachments(paths).await;
    for s in skipped {
        w.emitter
            .toast(ToastKind::Info, format!("Not attached: {s}"));
    }
    if !files.is_empty() {
        w.emitter.emit(Event::AttachmentsAdded {
            chat_session_id,
            files,
        });
    }
}

// ---------------------------------------------------------------------------
// Backends for the model picker
// ---------------------------------------------------------------------------

pub fn read_backends(
    db: &Database,
) -> (
    Vec<claudette::agent_backend::AgentBackendConfig>,
    BackendGates,
) {
    let get = |k: &str| db.get_app_setting(k).ok().flatten();
    let gates = BackendGates::from_settings(get);
    let raw = get(BACKENDS_KEY);
    (load_backends(raw.as_deref(), gates), gates)
}

pub async fn load_backend_list(w: &Worker) {
    if let Ok((backends, gates)) = with_db(w, |db| Ok(read_backends(db))).await {
        w.emitter.emit(Event::Backends { backends, gates });
    }
}

// ---------------------------------------------------------------------------
// Slash commands
// ---------------------------------------------------------------------------

pub mod slash;

pub fn egui_builtins() -> Vec<SlashCommand> {
    let mut builtins = claudette::slash_commands::native_command_registry();
    builtins.push(SlashCommand {
        name: "fork".into(),
        description: "Fork this workspace at its latest turn".into(),
        source: "builtin".into(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(claudette::slash_commands::NativeKind::LocalAction),
    });
    builtins
}

pub async fn load_slash_commands(w: &Worker, workspace_id: String, worktree: String) {
    let ws = workspace_id.clone();
    let commands = crate::backend::blocking(move || {
        // Core discovery resolves user/project overrides. Prepending a
        // second native registry would silently undo that precedence.
        let mut all =
            claudette::slash_commands::discover_slash_commands(Some(Path::new(&worktree)));
        for builtin in egui_builtins() {
            if !all
                .iter()
                .any(|x| x.name.eq_ignore_ascii_case(&builtin.name))
            {
                all.push(builtin);
            }
        }
        all
    })
    .await
    .unwrap_or_else(|_| egui_builtins());
    let usage = with_db(w, move |db| {
        db.get_slash_command_usage(&ws).map_err(|e| e.to_string())
    })
    .await
    .unwrap_or_default();
    w.emitter.emit(Event::SlashCommands {
        workspace_id,
        commands,
        usage,
    });
}

// ---------------------------------------------------------------------------
// `/add-dir`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirOp {
    /// Hydrate quietly when a chat opens.
    Load,
    List,
    Add(Vec<String>),
    Remove(Vec<String>),
    Clear,
    /// No arguments: open a folder picker.
    Pick,
}

pub async fn session_dirs(w: &Worker, chat_session_id: String, worktree: String, op: DirOp) {
    let op = match op {
        DirOp::Pick => match pick(PickKind::SessionDirs).await {
            Ok(p) if !p.is_empty() => {
                DirOp::Add(p.into_iter().map(|p| p.display().to_string()).collect())
            }
            Ok(_) => return,
            Err(e) => {
                w.emitter.toast(ToastKind::Error, e);
                return;
            }
        },
        other => other,
    };
    let cs = chat_session_id.clone();
    let quiet = op == DirOp::Load;
    let result = with_db(w, move |db| {
        use crate::i18n::{t, tf};
        use claudette::session_dirs as sd;
        let wt = Some(Path::new(&worktree));
        let mut notes = Vec::new();
        let path_note = |key, path: &str| tf("chat", key, &[("path", &path)]);
        match op {
            DirOp::Add(paths) => {
                for path in paths {
                    notes.push(match sd::add_session_dir(db, &cs, &path, wt) {
                        Ok(r) => path_note(
                            if r.is_worktree_root {
                                "slash_add_dir_is_workspace"
                            } else if r.already_present {
                                "slash_add_dir_already"
                            } else {
                                "slash_add_dir_added"
                            },
                            &r.path,
                        ),
                        Err(e) => e,
                    });
                }
            }
            DirOp::Remove(paths) => {
                for path in paths {
                    notes.push(match sd::remove_session_dir(db, &cs, &path, wt) {
                        Ok(r) => match r.removed {
                            Some(dir) => path_note("slash_add_dir_removed", &dir),
                            None => path_note("slash_add_dir_not_found", &path),
                        },
                        Err(e) => e,
                    });
                }
            }
            DirOp::Clear => {
                let count = sd::clear_session_dirs(db, &cs)?;
                notes.push(if count == 0 {
                    t("chat", "slash_add_dir_none_to_clear").to_owned()
                } else {
                    tf("chat", "slash_add_dir_cleared", &[("count", &count)])
                });
            }
            DirOp::List => {
                let dirs = sd::list_session_dirs(db, &cs)?;
                if dirs.is_empty() {
                    notes.push(t("chat", "slash_add_dir_list_empty").to_owned());
                } else {
                    notes.push(t("chat", "slash_add_dir_list_header").to_owned());
                    notes.extend(dirs.iter().map(|p| format!("- `{p}`")));
                }
                return Ok((dirs, notes));
            }
            DirOp::Load | DirOp::Pick => {}
        }
        Ok((sd::list_session_dirs(db, &cs)?, notes))
    })
    .await;
    let text = match result {
        Ok((dirs, notes)) => {
            w.emitter.emit(Event::SessionDirs {
                chat_session_id: chat_session_id.clone(),
                dirs,
            });
            notes.join("\n")
        }
        Err(e) if quiet => {
            w.emitter.toast(ToastKind::Error, e);
            return;
        }
        Err(e) => e,
    };
    if !text.is_empty() {
        w.emitter.emit(Event::SlashResult(slash::Outcome::Message {
            session: chat_session_id,
            text,
        }));
    }
}

// ---------------------------------------------------------------------------
// Fork + naming
// ---------------------------------------------------------------------------

fn now_secs() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default()
}

/// A footer always supplies the exact checkpoint. The palette and tab
/// actions intentionally fork from the latest completed turn.
pub async fn fork_workspace(
    w: &Worker,
    workspace_id: String,
    chat_session_id: Option<String>,
    checkpoint_id: Option<String>,
) {
    let source = workspace_id.clone();
    let runtime = w.runtime.clone();
    let path = w.db_path.clone();
    let handle = tokio::runtime::Handle::current();
    let result = crate::backend::blocking(move || {
        handle.block_on(async move {
            let mut db = Database::open(&path).map_err(|e| e.to_string())?;
            let cp = if let Some(id) = checkpoint_id {
                let cp = db
                    .get_checkpoint(&id)
                    .map_err(|e| e.to_string())?
                    .ok_or("The selected checkpoint no longer exists.")?;
                if cp.workspace_id != workspace_id
                    || chat_session_id.as_deref() != Some(cp.chat_session_id.as_str())
                {
                    return Err("That checkpoint belongs to a different chat.".to_string());
                }
                cp
            } else if let Some(cs) = chat_session_id.as_deref() {
                db.list_checkpoints_for_session(cs)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .last()
                    .ok_or("This chat session has no completed turn to fork from yet.")?
            } else {
                db.latest_checkpoint(&workspace_id)
                    .map_err(|e| e.to_string())?
                    .ok_or("This workspace has no completed turn to fork from yet.")?
            };
            let (mode, custom) = claudette::ops::workspace::read_branch_prefix_settings(&db);
            let prefix = claudette::ops::workspace::resolve_branch_prefix(&mode, &custom).await;
            let base = super::data::worktree_base(&db);
            let out = claudette::fork::fork_workspace_at_checkpoint(
                &mut db,
                claudette::fork::ForkInputs {
                    source_workspace_id: &workspace_id,
                    checkpoint_id: &cp.id,
                    worktree_base: &base,
                    branch_prefix: &prefix,
                    db_path: &path,
                    now_iso: now_secs,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            let session = db
                .default_session_id_for_workspace(&out.workspace.id)
                .map_err(|e| e.to_string())?
                .ok_or("The new workspace has no default chat.")?;
            if !out.session_resumed
                && let Err(error) = continuation::fork(&db, &runtime, &cp, &session).await
            {
                tracing::warn!(%error, "Could not prepare the fork's conversation history");
            }
            Ok::<_, String>((out.workspace, session))
        })
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    w.emitter.emit(Event::Forked {
        source,
        result: result.map(|(ws, cs)| (Box::new(ws), cs)),
    });
}

/// The small model that names chats and branches
/// (`workspace_naming_model:<backend>` override first).
pub async fn naming_target(
    w: &Worker,
    runtime: claudette::agent_backend::AgentBackendRuntime,
    session_model: Option<String>,
) -> claudette::agent::NamingTarget {
    let backend_id = runtime
        .backend_id
        .clone()
        .unwrap_or_else(|| "anthropic".to_string());
    let bid = backend_id.clone();
    let target = with_db(w, move |db| {
        let configured = db
            .get_app_setting(&claudette::agent::workspace_naming_model_setting_key(&bid))
            .ok()
            .flatten();
        let (backends, _) = read_backends(db);
        let backend = backends
            .into_iter()
            .find(|b| b.id == bid)
            .unwrap_or_else(claudette::agent_backend::AgentBackendConfig::builtin_anthropic);
        Ok(claudette::agent::resolve_naming_model(
            &backend,
            configured.as_deref(),
            session_model.as_deref(),
        ))
    })
    .await
    .unwrap_or(None);
    claudette::agent::NamingTarget {
        runtime,
        model: target,
    }
}

/// `try_generate_session_name`: name a session from its first prompt.
/// Writes only when the user never renamed it.
pub async fn auto_name_session(
    w: &Worker,
    chat_session_id: String,
    worktree: String,
    prompt: String,
    target: claudette::agent::NamingTarget,
    ws_env: claudette::env::WorkspaceEnv,
) {
    let name = match claudette::agent::generate_session_name_with_target(
        &prompt,
        &worktree,
        Some(&ws_env),
        &target,
    )
    .await
    {
        Ok(n) => n,
        Err(e) => {
            tracing::debug!(target: "claudette::egui", error = %e, "session auto-naming failed");
            return;
        }
    };
    let (cs, n) = (chat_session_id.clone(), name.clone());
    if let Ok(true) = with_db(w, move |db| {
        db.set_session_name_from_haiku(&cs, &n)
            .map_err(|e| e.to_string())
    })
    .await
    {
        w.emitter.emit(Event::SessionRenamed {
            chat_session_id,
            name,
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_closed_picker_is_silent() {
        use super::cancelled;
        assert!(cancelled(
            "macos",
            Some(1),
            "execution error: User canceled. (-128)"
        ));
        assert!(!cancelled("macos", Some(1), "syntax error"));
        assert!(cancelled("linux", Some(1), ""));
        assert!(!cancelled("linux", Some(1), "cannot open display: :0"));
        assert!(!cancelled("linux", Some(255), ""));
        assert!(!cancelled("windows", Some(1), ""));
    }
    use super::*;

    #[test]
    fn media_types_cover_images_docs_and_text() {
        assert_eq!(media_type_for("a.PNG"), Some("image/png"));
        assert_eq!(media_type_for("spec.pdf"), Some("application/pdf"));
        assert_eq!(media_type_for("main.rs"), Some("text/plain"));
        assert_eq!(media_type_for("a.exe"), None);
        assert_eq!(media_type_for("README"), None);
    }

    #[tokio::test]
    async fn reading_attachments_keeps_text_and_skips_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let txt = dir.path().join("notes.md");
        std::fs::write(&txt, "# hi").unwrap();
        let bin = dir.path().join("tool.exe");
        std::fs::write(&bin, [0u8; 4]).unwrap();
        let (files, skipped) = read_attachments(vec![txt, bin]).await;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].text.as_deref(), Some("# hi"));
        assert_eq!(files[0].media_type, "text/markdown");
        assert_eq!(skipped.len(), 1);
        let fa = files[0].to_file_attachment();
        assert_eq!(fa.filename.as_deref(), Some("notes.md"));
    }

    #[test]
    fn builtins_include_the_composer_commands() {
        let names: Vec<String> = egui_builtins().into_iter().map(|c| c.name).collect();
        for n in ["clear", "compact", "plan", "fork", "add-dir"] {
            assert!(names.contains(&n.to_string()), "{n}");
        }
    }
}
