//! A trust action is an explicit decision in the modal, never a provider-supplied command.
use super::{Worker, env, env_cache, with_db};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Provider {
    Direnv,
    Mise,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "env-direnv" => Some(Self::Direnv),
            "env-mise" => Some(Self::Mise),
            _ => None,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Direnv => "env-direnv",
            Self::Mise => "env-mise",
        }
    }
    pub fn program(self) -> &'static str {
        match self {
            Self::Direnv => "direnv",
            Self::Mise => "mise",
        }
    }
    fn argument(self) -> &'static str {
        match self {
            Self::Direnv => "allow",
            Self::Mise => "trust",
        }
    }
    pub fn command(self) -> String {
        format!("{} {}", self.program(), self.argument())
    }

    fn config(self, path: &Path) -> Option<PathBuf> {
        let names: &[&str] = match self {
            Self::Direnv => &[".envrc"],
            Self::Mise => &["mise.toml", ".mise.toml", ".tool-versions"],
        };
        names
            .iter()
            .map(|name| path.join(name))
            .find(|p| p.is_file())
    }
}

pub(crate) fn excerpt(s: &str) -> String {
    if s.len() <= 1200 {
        s.to_owned()
    } else {
        format!("{}…", &s[..s.floor_char_boundary(1200)])
    }
}

async fn digest(path: &Path) -> Result<String, String> {
    let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

async fn run(provider: Provider, path: &Path, config: &Path) -> Result<Option<String>, String> {
    let before = digest(config).await?;
    let mut cmd = claudette::process::command(provider.program());
    cmd.arg(provider.argument())
        .kill_on_drop(true)
        .current_dir(path)
        .env_clear()
        .env("PATH", claudette::env::enriched_path())
        .stdin(std::process::Stdio::null());
    for key in [
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "TERM",
        "LANG",
        "LC_ALL",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    let output = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| format!("{} timed out", provider.command()))?
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "{} failed ({}) {}",
            provider.command(),
            output.status,
            excerpt(String::from_utf8_lossy(&output.stderr).trim())
        ));
    }
    if digest(config).await? != before {
        return Err(format!(
            "{} changed during approval. Review it and retry.",
            config.display()
        ));
    }
    Ok((provider == Provider::Direnv).then_some(before))
}

const GATED: &str = "Allow this workspace's code before trusting its config";
const APPROVED: &str = "approved_envrc_sha256s";
fn remember(
    db: &claudette::db::Database,
    repo: &str,
    provider: Provider,
    mut digests: BTreeSet<String>,
) -> Result<(), String> {
    match provider {
        Provider::Direnv => {
            if digests.is_empty() {
                return Ok(());
            }
            if let Some(serde_json::Value::Array(old)) =
                env::repo_overrides(db, repo, provider.key()).get(APPROVED)
            {
                digests.extend(old.iter().filter_map(|s| s.as_str().map(str::to_owned)));
            }
            env::set_repo_override(
                db,
                repo,
                provider.key(),
                APPROVED,
                Some(serde_json::json!(digests)),
            )
        }
        Provider::Mise => env::set_repo_override(
            db,
            repo,
            provider.key(),
            "repo_trust",
            Some(serde_json::json!("allow")),
        ),
    }
}

/// The checkouts an approval made in `selected` covers.
///
/// Untrusted workspaces are left out: approving a config there would save a
/// trust decision (the tool's own, or an `.envrc` hash that then
/// auto-approves the same file elsewhere) for a stranger's code.
fn scope(
    db: &claudette::db::Database,
    repo: &str,
    selected: &Path,
) -> Result<BTreeSet<PathBuf>, String> {
    let plain = |p: &str| PathBuf::from(claudette::path::strip_verbatim_prefix(p));
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let untrusted: BTreeSet<PathBuf> = workspaces
        .iter()
        .filter_map(|ws| Some((ws, plain(ws.worktree_path.as_deref()?))))
        .filter(|(ws, path)| claudette::code_trust::effective(ws.code_trust, path).is_untrusted())
        .map(|(_, path)| path)
        .collect();
    let gated = |path: &Path| {
        untrusted.contains(path) || claudette::code_trust::trust_at(path).is_untrusted()
    };
    if gated(selected) {
        return Err(GATED.into());
    }
    let paths = env::repo_worktree_paths(db, repo);
    let paths = paths.iter().map(|p| plain(p)).filter(|p| !gated(p));
    Ok(paths.collect())
}

/// Trust covers the main checkout and existing
/// worktrees. Only successful, unchanged .envrc files get a content approval.
pub(super) async fn approve(
    w: &Worker,
    repo: &str,
    provider: Provider,
    selected: &Path,
) -> Result<(), String> {
    let (id, at) = (repo.to_owned(), selected.to_owned());
    let paths = with_db(w, move |db| {
        if claudette::env_provider::load_disabled_providers(db, &id).contains(provider.key()) {
            return Err("This provider is disabled for the project".into());
        }
        scope(db, &id, &at)
    })
    .await?;
    if !paths.contains(selected) || provider.config(selected).is_none() {
        return Err("The configuration changed. Reload the environment and retry.".into());
    }
    let (approved, failure) =
        approve_each(w, provider, paths, selected, |path, config| async move {
            run(provider, &path, &config).await
        })
        .await;
    if failure.is_none() || !approved.is_empty() {
        let id = repo.to_owned();
        with_db(w, move |db| remember(db, &id, provider, approved)).await?;
    }
    failure.map_or(Ok(()), Err)
}

/// Approve the configs of `paths` one after the other. Returns the approved
/// contents and what failed.
async fn approve_each<F>(
    w: &Worker,
    provider: Provider,
    paths: BTreeSet<PathBuf>,
    selected: &Path,
    run: impl Fn(PathBuf, PathBuf) -> F,
) -> (BTreeSet<String>, Option<String>)
where
    F: Future<Output = Result<Option<String>, String>>,
{
    let mut approved = BTreeSet::new();
    let mut failure = None;
    for path in paths {
        // The approvals before this one took time.
        let in_use = claudette::code_trust::in_use::in_use(&w.db_path, &path).await;
        if claudette::code_trust::trust_at(&path).is_untrusted() {
            if path == selected {
                failure = Some(GATED.into());
            }
            continue;
        }
        let Some(config) = provider.config(&path) else {
            continue;
        };
        let ran = match in_use {
            Ok(_in_use) => run(path.clone(), config).await,
            Err(error) => Err(error),
        };
        match ran {
            Ok(digest) => {
                approved.extend(digest);
                env_cache().invalidate(&path, Some(provider.key()));
            }
            Err(error) => {
                if path == selected || failure.is_none() {
                    failure = Some(format!("{} — {error}", path.display()));
                }
            }
        }
    }
    (approved, failure)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_trust_uses_only_known_programs_and_approved_contents() {
        let scratch = tempfile::tempdir().unwrap();
        let db = claudette::db::Database::open(&scratch.path().join("data")).unwrap();
        assert_eq!(
            Provider::parse("env-direnv").unwrap().command(),
            "direnv allow"
        );
        assert_eq!(Provider::parse("env-mise").unwrap().command(), "mise trust");
        assert!(Provider::parse("env-dotenv").is_none());
        assert!(Provider::parse("env-direnv --help").is_none());
        assert!(Provider::Direnv.config(scratch.path()).is_none());
        for group in [["b", "a"], ["a", "c"]] {
            remember(
                &db,
                "r",
                Provider::Direnv,
                group.into_iter().map(String::from).collect(),
            )
            .unwrap();
        }
        let settings = env::repo_overrides(&db, "r", "env-direnv");
        assert_eq!(settings[APPROVED], serde_json::json!(["a", "b", "c"]));
        assert!(!settings.contains_key("repo_trust"));
        assert!(env::repo_overrides(&db, "other", "env-direnv").is_empty());
        remember(&db, "r", Provider::Mise, Default::default()).unwrap();
        assert_eq!(
            env::repo_overrides(&db, "r", "env-mise")["repo_trust"],
            "allow"
        );
        assert_eq!(excerpt(&"文".repeat(410)), format!("{}…", "文".repeat(400)));
        assert_eq!(
            excerpt(&format!("{}字", "a".repeat(1199))),
            format!("{}…", "a".repeat(1199))
        );
    }

    /// The Trust button runs `direnv allow` / `mise trust` and saves the
    /// `.envrc` hash, so an untrusted worktree must never be in its scope.
    #[test]
    fn the_trust_button_leaves_untrusted_workspaces_out() {
        let base = tempfile::tempdir().unwrap();
        let path = |name: &str| base.path().join(name);
        let text = |name: &str| Some(path(name).to_string_lossy().into_owned());
        let db = claudette::db::Database::open_in_memory().unwrap();
        let mut repo = crate::state::tests_support::repository("r");
        repo.path = text("main").unwrap();
        db.insert_repository(&repo).unwrap();
        // A row that was lost and imported again still has its marker.
        std::fs::create_dir_all(path("marked").join(".git")).unwrap();
        claudette::code_trust::write_marker(&path("marked")).unwrap();
        for id in ["own", "fork", "marked"] {
            let mut ws = crate::state::tests_support::workspace(id);
            ws.worktree_path = text(id);
            if id == "fork" {
                ws.code_trust = claudette::model::CodeTrust::Untrusted;
            }
            db.insert_workspace(&ws).unwrap();
        }
        for selected in ["main", "own"] {
            let paths = scope(&db, "r", &path(selected)).unwrap();
            assert!(paths.into_iter().eq([path("main"), path("own")]));
        }
        for selected in ["fork", "marked"] {
            let refused = scope(&db, "r", &path(selected)).unwrap_err();
            assert!(refused.starts_with("Allow this workspace's code"));
        }
    }

    /// A checkout may have been replaced while the ones before it were approved,
    /// and none may be during its approval.
    #[tokio::test]
    async fn each_checkout_is_judged_and_held_when_its_turn_comes() {
        let f = crate::backend::turn::test_live::Fixture::new();
        let paths: BTreeSet<PathBuf> = ["a", "b"].map(|name| f.dir.path().join(name)).into();
        for path in &paths {
            std::fs::create_dir_all(path.join(".git")).unwrap();
            std::fs::write(path.join(".envrc"), "").unwrap();
        }
        let [a, b] = &paths.iter().cloned().collect::<Vec<_>>()[..] else {
            unreachable!()
        };
        let ran = std::sync::Mutex::new(Vec::new());
        let locks = f.dir.path().join("worktree-locks");
        let approve = async |path: PathBuf, _: PathBuf| {
            let free = std::fs::read_dir(&locks).unwrap().filter(|lock| {
                let lock = std::fs::File::open(lock.as_ref().unwrap().path()).unwrap();
                lock.try_lock().is_ok()
            });
            assert_eq!(free.count(), 0, "the files could be replaced");
            ran.lock().unwrap().push(path);
            claudette::code_trust::write_marker(b).unwrap();
            Ok(None)
        };
        let (_, failure) = approve_each(&f.w, Provider::Direnv, paths.clone(), a, approve).await;
        assert_eq!(
            (failure, ran.lock().unwrap().as_slice()),
            (None, &[a.clone()][..])
        );
    }

    #[tokio::test]
    async fn env_direnv_digest_follows_contents_across_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".envrc");
        let copy = dir.path().join("copy");
        tokio::fs::write(&path, "same").await.unwrap();
        tokio::fs::copy(&path, &copy).await.unwrap();
        let a = digest(&path).await.unwrap();
        assert_eq!(a, digest(&copy).await.unwrap());
        tokio::fs::write(&copy, "other").await.unwrap();
        assert_ne!(a, digest(&copy).await.unwrap());
    }
}
