//! Setup runs belong to the new workspace's first chat. UI callers can
//! review a command. Factory creation runs setup directly, while CLI
//! and remote creates only honor an existing opt-in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use claudette::code_trust::in_use::in_use;
use claudette::db::Database;
use claudette::model::{Repository, Workspace, WorkspaceStatus};
use claudette::ops::workspace::{PreparedSetup, SetupOutputSink, SetupResult};

use tokio::sync::OwnedMutexGuard;

use super::ToastKind;
use super::{Event, Worker, with_db};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    Interactive,
    Unattended,
    Factory,
    Skip,
}

impl Policy {
    pub(super) fn unattended(skip: bool) -> Self {
        if skip { Self::Skip } else { Self::Unattended }
    }
}

#[derive(Clone, Debug)]
pub struct Review {
    pub workspace_id: String,
    pub session_id: String,
    pub setup: PreparedSetup,
    repo_id: String,
    repo_path: String,
    worktree: String,
}

impl Review {
    /// For the debug driver: `setup` under review in no real worktree.
    pub fn sample(workspace_id: String, repo_id: String, setup: PreparedSetup) -> Self {
        Self {
            workspace_id,
            session_id: String::new(),
            setup,
            repo_id,
            repo_path: String::new(),
            worktree: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Update {
    Review(Review),
    AutoRun(String),
    Running {
        session_id: String,
        workspace_id: String,
        source: &'static str,
    },
    Finished {
        session_id: String,
        workspace_id: String,
        name: String,
        result: SetupResult,
    },
}

fn emit(w: &Worker, update: Update) {
    w.emitter.emit(Event::Setup(Box::new(update)));
}

fn finish(w: &Worker, ws: &Workspace, session_id: &str, result: SetupResult) {
    emit(
        w,
        Update::Finished {
            session_id: session_id.into(),
            workspace_id: ws.id.clone(),
            name: ws.name.clone(),
            result,
        },
    );
}

/// The gates that wait for a setup script, by worktree.
static WAITING: Mutex<BTreeMap<PathBuf, OwnedMutexGuard<()>>> = Mutex::new(BTreeMap::new());

/// Holds back all that needs the environment of a new workspace: its terminals,
/// its agent, the window's own preparation. Until it is dropped, or
/// [`stop_waiting`].
pub(crate) struct EnvWaits(Option<PathBuf>);

impl Drop for EnvWaits {
    fn drop(&mut self) {
        if let Some(worktree) = &self.0 {
            WAITING.lock().unwrap().remove(worktree);
        }
    }
}

/// For a request that needs the workspace's environment now. It may come from
/// the setup script itself (`claudette chat send`), and then each would wait
/// for the other.
pub(crate) async fn stop_waiting(w: &Worker, workspace_id: &str) {
    if WAITING.lock().unwrap().is_empty() {
        return;
    }
    let id = workspace_id.to_owned();
    let worktree = with_db(w, move |db| {
        let all = db.list_workspaces().map_err(|e| e.to_string())?;
        let ws = all.into_iter().find(|ws| ws.id == id);
        Ok(ws.and_then(|ws| ws.worktree_path))
    });
    if let Ok(Some(worktree)) = worktree.await {
        WAITING.lock().unwrap().remove(Path::new(&worktree));
    }
}

/// Take it before anyone hears of the workspace, for [`after_create`]. A setup
/// script may be what makes the environment work (`direnv allow`,
/// `mise install`, a `.env` from a template), so one that runs unasked goes
/// before the providers.
pub(crate) async fn env_waits(ws: &Workspace, repo: &Repository, policy: Policy) -> EnvWaits {
    let worktree = ws.worktree_path.as_ref().map(PathBuf::from);
    let Some(worktree) = worktree.filter(|_| runs_unasked(repo, policy)) else {
        return EnvWaits(None);
    };
    let gate = super::workspace_env::resolve_gate(&worktree).await;
    WAITING.lock().unwrap().insert(worktree.clone(), gate);
    EnvWaits(Some(worktree))
}

fn runs_unasked(repo: &Repository, policy: Policy) -> bool {
    match policy {
        Policy::Skip => false,
        Policy::Factory => true,
        Policy::Interactive | Policy::Unattended => repo.setup_script_auto_run,
    }
}

pub(crate) async fn after_create(
    w: &Worker,
    ws: &Workspace,
    session_id: &str,
    repo: &Repository,
    policy: Policy,
    waits: EnvWaits,
) -> Option<SetupResult> {
    if policy == Policy::Skip {
        return None;
    }
    // Untrusted code never runs it, so don't ask about it either.
    if ws.worktree_path.as_deref().is_some_and(|wt| {
        claudette::code_trust::effective(ws.code_trust, Path::new(wt)).is_untrusted()
    }) {
        return None;
    }
    let run_now = runs_unasked(repo, policy);
    let path = repo.path.clone();
    let fallback = repo.setup_script.clone();
    let resolved =
        super::blocking(move || PreparedSetup::resolve(Path::new(&path), fallback.as_deref()))
            .await;
    let setup = match resolved {
        Ok(Ok(Some(setup))) if !setup.script().trim().is_empty() => setup,
        Ok(Ok(_)) => return None,
        Ok(Err(failure)) => {
            if run_now {
                finish(w, ws, session_id, failure.clone());
                return Some(failure);
            }
            w.emitter.toast(ToastKind::Error, failure.output);
            return None;
        }
        Err(e) => {
            w.emitter.toast(ToastKind::Error, e.to_string());
            return None;
        }
    };
    if run_now {
        return run(w, ws, session_id, repo, setup, Some(waits)).await;
    }
    if policy == Policy::Interactive {
        emit(
            w,
            Update::Review(Review {
                workspace_id: ws.id.clone(),
                session_id: session_id.into(),
                setup,
                repo_id: repo.id.clone(),
                repo_path: repo.path.clone(),
                worktree: ws.worktree_path.clone()?,
            }),
        );
    } else {
        w.emitter.toast(
            ToastKind::Info,
            "Setup script skipped — enable Auto-run in Repository settings to run automatically.",
        );
    }
    None
}

// Reject a stale approval after archive, deletion, moving the project or
// closing the session. Never apply consent to a different project.
fn validate(db: &Database, review: &Review) -> Result<(Workspace, Repository), String> {
    let ws = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|ws| {
            ws.id == review.workspace_id
                && ws.repository_id == review.repo_id
                && ws.status == WorkspaceStatus::Active
                && !ws.sleeping
                && ws.worktree_path.as_deref() == Some(review.worktree.as_str())
        })
        .ok_or("Setup workspace is no longer available")?;
    let repo = db
        .get_repository(&review.repo_id)
        .map_err(|e| e.to_string())?
        .filter(|r| r.path == review.repo_path)
        .ok_or("Setup repository has moved or was removed")?;
    db.get_chat_session(&review.session_id)
        .map_err(|e| e.to_string())?
        .filter(|s| s.workspace_id == ws.id && s.archived_at.is_none())
        .ok_or("Setup chat is no longer available")?;
    Ok((ws, repo))
}

pub(super) async fn approve(w: &Worker, review: Review, remember: bool) {
    let checked = with_db(w, move |db| {
        let (ws, repo) = validate(db, &review)?;
        let saved = remember.then(|| {
            db.update_repository_setup_script_auto_run(&repo.id, true)
                .map_err(|e| e.to_string())
        });
        Ok((ws, repo, review, saved))
    })
    .await;
    let (ws, repo, review, saved) = match checked {
        Ok(value) => value,
        Err(err) => {
            w.emitter.toast(ToastKind::Error, err);
            return;
        }
    };
    match saved {
        Some(Ok(())) => emit(w, Update::AutoRun(repo.id.clone())),
        Some(Err(err)) => w.emitter.toast(
            ToastKind::Error,
            format!("Failed to save auto-run preference: {err}"),
        ),
        None => {}
    }
    run(w, &ws, &review.session_id, &repo, review.setup, None).await;
}

/// `first`: right after the create, before the providers. The script then gets
/// the user's shell environment and the workspace's inputs; one the user
/// approved later gets the workspace's environment.
async fn run(
    w: &Worker,
    ws: &Workspace,
    session_id: &str,
    repo: &Repository,
    setup: PreparedSetup,
    first: Option<EnvWaits>,
) -> Option<SetupResult> {
    let worktree_path = ws.worktree_path.clone()?;
    let _in_use = match in_use(&w.db_path, Path::new(&worktree_path)).await {
        Ok(in_use) => in_use,
        Err(error) => {
            w.emitter.toast(ToastKind::Error, error);
            return None;
        }
    };
    // Read again: the row in hand may be older than the gate.
    let mut ws = ws.clone();
    ws.code_trust = super::code_trust::of(w, &ws.id).await;
    let ws = &ws;
    if claudette::code_trust::effective(ws.code_trust, Path::new(&worktree_path)).is_untrusted() {
        return None;
    }
    emit(
        w,
        Update::Running {
            session_id: session_id.into(),
            workspace_id: ws.id.clone(),
            source: setup.source(),
        },
    );
    super::terminal::reveal_setup(w, ws.id.clone(), session_id.into()).await;
    let info = super::workspace_env::info(ws, repo, worktree_path);
    let env = match &first {
        Some(_) => {
            let mut env = super::workspace_env::before_providers(w, &info).await;
            env.add_inputs(ws.input_values.clone().unwrap_or_default());
            env
        }
        None => super::workspace_env::resolve(w, &info, false).await,
    };
    let result = setup
        .run(
            ws,
            Path::new(&repo.path),
            Path::new(&info.worktree_path),
            repo.base_branch.as_deref(),
            repo.default_remote.as_deref(),
            Some(&env),
            crate::terminal::transcript::Sink::new(&ws.id)
                .map(|sink| sink as Arc<dyn SetupOutputSink>),
        )
        .await;
    if let Some(result) = &result {
        finish(w, ws, session_id, result.clone());
    }
    if let Some(waits) = first {
        drop(waits);
        // Fill the cache for the terminal and the agent.
        super::workspace_env::resolve(w, &info, false).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        AppState,
        tests_support::{repository, workspace},
    };

    fn request(dir: &Path) -> Review {
        Review {
            repo_id: "r".into(),
            repo_path: repository("r").path,
            workspace_id: "w".into(),
            session_id: "c".into(),
            worktree: workspace("w").worktree_path.unwrap(),
            setup: PreparedSetup::resolve(dir, Some("echo test"))
                .unwrap()
                .unwrap(),
        }
    }

    #[test]
    fn closing_review_clears_opt_in_even_when_another_review_is_queued() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = AppState::default();
        s.setup.reviews.push_back(request(dir.path()));
        let mut next = request(dir.path());
        next.session_id = "second".into();
        s.setup.reviews.push_back(next);
        s.setup.remember = true;
        crate::setup_state::respond(&mut s, false);
        assert!(!s.setup.remember);
        assert!(s.outbox.is_empty());
        crate::setup_state::respond(&mut s, true);
        assert!(
            matches!(&s.outbox[..], [crate::backend::Command::ApproveSetup(r, false)] if r.session_id=="second")
        );
        crate::setup_state::respond(&mut s, true);
        assert_eq!(s.outbox.len(), 1);
    }

    /// It may be what makes the environment work, so it runs before the
    /// providers, and everything that wants them waits for it. One the user
    /// approves later runs in the workspace's environment.
    #[cfg(unix)]
    #[tokio::test]
    async fn setup_on_create_goes_before_the_env_providers() {
        use crate::backend::turn::test_live::Fixture;
        use crate::backend::workspace_env::{info, resolve, resolve_gate};
        let f = Fixture::new();
        let worktree = f.dir.path().join("wt");
        std::fs::create_dir(&worktree).unwrap();
        std::fs::write(worktree.join(".env"), "FROM_DOTENV=stale\n").unwrap();
        let chat = f.workspace("w");
        let mut ws = workspace("w");
        ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
        ws.input_values = Some([("TICKET".to_string(), "7".to_string())].into());
        let mut repo = f.db().get_repository("r").unwrap().unwrap();
        repo.setup_script = Some(
            "echo \"$TICKET:$FROM_DOTENV\" >> seen; sleep 0.3; echo FROM_DOTENV=made > .env".into(),
        );
        repo.setup_script_auto_run = true;
        let seen = || std::fs::read_to_string(worktree.join("seen")).unwrap();

        let waits = env_waits(&ws, &repo, Policy::Unattended).await;
        let created = after_create(&f.w, &ws, &chat, &repo, Policy::Unattended, waits);
        let other = async {
            drop(resolve_gate(&worktree).await);
            std::fs::read_to_string(worktree.join(".env")).unwrap()
        };
        let (result, env_when_free) = tokio::join!(created, other);
        assert!(result.unwrap().success);
        assert_eq!(seen(), "7:\n");
        assert_eq!(env_when_free, "FROM_DOTENV=made\n");
        let info = info(&ws, &repo, worktree.to_string_lossy().into_owned());
        let env = resolve(&f.w, &info, false).await;
        assert_eq!(env.vars["FROM_DOTENV"], Some("made".into()));

        let script = PreparedSetup::resolve(f.dir.path(), repo.setup_script.as_deref());
        let script = script.unwrap().unwrap();
        run(&f.w, &ws, &chat, &repo, script, None).await.unwrap();
        assert_eq!(seen(), "7:\n:made\n");
    }

    /// An app started from the Finder has none of what the user's shell sets,
    /// and the script may need it as much as a terminal does.
    #[cfg(unix)]
    #[tokio::test]
    async fn setup_on_create_gets_the_users_shell_environment() {
        use crate::backend::turn::test_live::Fixture;
        let vars = [
            ("CLAUDETTE_TEST_SDKROOT", "/sdk"),
            ("CLAUDETTE_TEST_INPUT", "shell"),
        ];
        claudette::env::install_shell_env_for_test(claudette::env::ShellEnv {
            vars: vars.map(|(k, v)| (k.to_string(), v.to_string())).into(),
            inherited: Default::default(),
            captured_at: std::time::SystemTime::UNIX_EPOCH,
        });
        for (disabled, expected) in [(false, "/sdk:input:0\n"), (true, ":input:0\n")] {
            let f = Fixture::new();
            if disabled {
                f.db()
                    .set_app_setting("shell_env:disabled", "true")
                    .unwrap();
            }
            let worktree = f.dir.path().join("wt");
            std::fs::create_dir(&worktree).unwrap();
            let chat = f.workspace("w");
            let mut ws = workspace("w");
            ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
            let input = ("CLAUDETTE_TEST_INPUT".to_string(), "input".to_string());
            ws.input_values = Some([input].into());
            let mut repo = f.db().get_repository("r").unwrap().unwrap();
            // The app's own tools stay on the `PATH`.
            let script = "command -v sh > /dev/null; \
                echo \"$CLAUDETTE_TEST_SDKROOT:$CLAUDETTE_TEST_INPUT:$?\" > seen";
            repo.setup_script = Some(script.into());
            repo.setup_script_auto_run = true;
            let waits = env_waits(&ws, &repo, Policy::Unattended).await;
            after_create(&f.w, &ws, &chat, &repo, Policy::Unattended, waits).await;
            let seen = std::fs::read_to_string(worktree.join("seen")).unwrap();
            assert_eq!(seen, expected);
        }
        claudette::env::invalidate_shell_env();
    }

    #[test]
    fn review_is_bound_to_the_workspace_path_and_open_session() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("qa.db")).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        let mut req = request(dir.path());
        req.session_id = db.create_chat_session("w").unwrap().id;
        validate(&db, &req).unwrap();
        let mut moved = req.clone();
        moved.worktree.push_str("-other");
        assert!(validate(&db, &moved).is_err());
        let mut different = req.clone();
        different.repo_path.push_str("-other");
        assert!(validate(&db, &different).is_err());
        db.archive_chat_session_only(&req.session_id).unwrap();
        assert!(validate(&db, &req).is_err());
    }
}
