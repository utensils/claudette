//! Real pushes to a real bare repository next door, and a provider that only
//! lives here and counts.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::json;
use tokio::sync::{Barrier, Semaphore};

use super::fake::{Create, Fake, git};
use super::*;
use crate::child_run::liveness::pid_is_alive;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::env_provider::ResolvedEnv;
use crate::git::push::PushError;
use crate::model::CodeTrust;
use crate::ops::changes::active_workspace;
use crate::plugin_runtime::host_api::WorkspaceInfo;
use crate::process::std_command;

const BRANCH: &str = "feat/dark-mode";
/// Longer than anything here takes when it works.
const SOON: Duration = Duration::from_secs(60);

/// A repository with an approved commit on [`BRANCH`], and its remote.
struct Scene {
    dir: tempfile::TempDir,
    fake: Fake,
    workspace: ActiveWorkspace,
    commit: String,
    branch: String,
    target: Target,
    trust: CodeTrust,
    limit: Duration,
    env: ResolvedEnv,
    semaphore: Semaphore,
    gates: PullRequestGates,
    saved: Mutex<Vec<Progress>>,
    /// The step whose save gives this instead.
    save_answers: Option<(&'static str, Result<bool, String>)>,
    /// The owner takes the approval back once this step is saved.
    approved_until: Option<&'static str>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Scene {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (repo, remote) = (dir.path().join("repo"), dir.path().join("remote.git"));
        for path in [&repo, &remote] {
            std::fs::create_dir(path).unwrap();
        }
        git(&remote, &["init", "--bare", "-b", "main"]);
        git(&repo, &["init", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Owner"),
            ("user.email", "owner@example.com"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("push.gpgsign", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            git(&repo, &["config", key, value]);
        }
        git(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        std::fs::write(repo.join("a"), "one\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "base"]);
        git(&repo, &["push", "origin", "main"]);
        git(&repo, &["checkout", "-b", BRANCH]);
        git(&repo, &["commit", "--allow-empty", "-m", "earlier"]);
        git(&repo, &["commit", "--allow-empty", "-m", "approved"]);
        let commit = git(&repo, &["rev-parse", "HEAD"]);

        let db = Database::open_in_memory().unwrap();
        let path = repo.to_str().unwrap();
        db.insert_repository(&make_repo("r", path, "repo")).unwrap();
        let mut workspace = make_workspace("w", "r", "ws");
        workspace.worktree_path = Some(path.into());
        db.insert_workspace(&workspace).unwrap();

        let fake = Fake::new(&remote, BRANCH);
        Self {
            log: fake.log.clone(),
            fake,
            workspace: active_workspace(&db, "w").unwrap(),
            commit,
            branch: BRANCH.into(),
            target: Target {
                remote: "origin".into(),
                base: "main".into(),
            },
            trust: CodeTrust::Trusted,
            limit: SOON,
            env: ResolvedEnv::default(),
            semaphore: Semaphore::new(4),
            gates: PullRequestGates::default(),
            saved: Mutex::default(),
            save_answers: None,
            approved_until: None,
            dir,
        }
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn hook(&self, script: &str) {
        let hook = self.repo().join(".git/hooks/pre-push");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A commit on the remote's branch that this repository does not have.
    fn somebody_pushes(&self) -> String {
        let other = self.dir.path().join("other");
        let remote = self.fake.remote.to_str().unwrap();
        git(self.dir.path(), &["clone", remote, "other"]);
        let _ = std_command("git")
            .args(["checkout", BRANCH])
            .current_dir(&other)
            .output();
        let as_other = ["-c", "user.name=O", "-c", "user.email=o@example.com"];
        let commit = [
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "other",
        ];
        git(&other, &[&as_other[..], &commit].concat());
        git(
            &other,
            &["push", "origin", &format!("HEAD:refs/heads/{BRANCH}")],
        );
        git(&other, &["rev-parse", "HEAD"])
    }

    /// The commit of the branch on the remote.
    fn pushed(&self) -> Option<String> {
        let full = format!("refs/heads/{}", self.branch);
        let listed = git(
            &self.fake.remote,
            &["for-each-ref", "--format=%(objectname)", &full],
        );
        (!listed.is_empty()).then_some(listed)
    }

    fn worktree<'a>(&'a self, path: &'a str) -> Worktree<'a> {
        Worktree {
            path,
            env: &self.env,
            limit: self.limit,
        }
    }

    async fn open_with(
        &self,
        gates: &PullRequestGates,
        before: Option<&Progress>,
        cancel: impl Future<Output = ()>,
    ) -> Ending {
        let repo = self.repo();
        let provider = Provider {
            ops: &self.fake,
            semaphore: &self.semaphore,
            name: "fake",
            workspace: WorkspaceInfo {
                id: "w".into(),
                branch: self.branch.clone(),
                ..Default::default()
            },
        };
        let request = Request {
            workspace: &self.workspace,
            worktree: self.worktree(repo.to_str().unwrap()),
            may: &|| {
                let saved = self.saved.lock().unwrap();
                let over = |p: &Progress| Some(name_of(&p.step)) == self.approved_until;
                if saved.iter().any(over) {
                    return Err(Reason::new(code::APPROVAL_OUTDATED, "over"));
                }
                match self.trust.is_trusted() {
                    true => Ok(()),
                    false => Err(Reason::not_trusted()),
                }
            },
            target: &self.target,
            commit: &self.commit,
            title: "Add a dark mode".into(),
            body: "Why".into(),
            pace: Pace {
                looks: 3,
                between: Duration::from_millis(20),
            },
        };
        let save = |progress: &Progress| {
            let name = name_of(&progress.step);
            if let Some((step, answer)) = &self.save_answers
                && *step == name
            {
                return answer.clone();
            }
            self.log.lock().unwrap().push(name.into());
            self.saved.lock().unwrap().push(progress.clone());
            Ok(true)
        };
        let opening = open(&provider, gates, &request, before, &save, cancel);
        tokio::time::timeout(SOON * 2, opening)
            .await
            .expect("it ends")
    }

    async fn open(&self) -> Ending {
        self.open_with(&self.gates, None, std::future::pending())
            .await
    }

    /// Go on after a crash: nothing is known but what was saved.
    async fn restart(&self) -> Ending {
        let before = self.saved.lock().unwrap().last().cloned();
        let gates = PullRequestGates::default();
        self.open_with(&gates, before.as_ref(), std::future::pending())
            .await
    }

    /// Run until the provider hangs, and crash there.
    async fn crash_when_it_hangs(&self) {
        tokio::select! {
            ending = self.open() => panic!("{ending:?}"),
            () = self.fake.hangs.notified() => {}
        }
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    /// The pull request with this number, at the approved commit.
    fn done(&self, number: u64, created: bool) -> Ending {
        Ending::Done {
            pull_request: OpenedPullRequest {
                number,
                url: format!("https://example.test/{number}"),
                commit: self.commit.clone(),
                created,
            },
        }
    }
}

fn name_of(step: &Step) -> &'static str {
    match step {
        Step::Pushing { .. } => "pushing",
        Step::Pushed => "pushed",
        Step::Creating => "creating",
        Step::Opened { .. } => "opened",
        Step::Created { .. } => "created",
    }
}

#[track_caller]
fn refused_for(ending: &Ending, why: &str) {
    assert!(
        matches!(ending, Ending::Refused { reason } if reason.text.contains(why)),
        "{ending:?}"
    );
}

#[track_caller]
fn unknown_for(ending: &Ending, why: &str) {
    assert!(
        matches!(ending, Ending::Unknown { reason } if reason.text.contains(why)),
        "{ending:?}"
    );
}

/// The push and every save come in this order, and nothing but the one commit
/// goes to the remote, whatever the person's settings would add.
#[tokio::test]
async fn it_pushes_the_commit_and_opens_one_pull_request() {
    let scene = Scene::new();
    let repo = scene.repo();
    git(&repo, &["tag", "-a", "v1", "-m", "v1"]);
    git(&repo, &["config", "push.followTags", "true"]);
    std::fs::write(repo.join("untracked"), "x").unwrap();
    assert_eq!(scene.open().await, scene.done(1, true));
    assert_eq!(scene.pushed().as_ref(), Some(&scene.commit));
    let log = [
        "pushing", "pushing", "pushed", "list", "creating", "create", "opened", "created",
    ];
    assert_eq!(scene.log(), log);
    assert_eq!(git(&scene.fake.remote, &["tag"]), "");
    let upstream = ["rev-parse", "--abbrev-ref", "@{upstream}"];
    assert_eq!(git(&repo, &upstream), format!("origin/{BRANCH}"));
}

#[tokio::test]
async fn a_branch_name_is_only_a_name() {
    let mut scene = Scene::new();
    scene.branch = "feat/ü$(touch${IFS}pwned);'\"&|<>!%#`x`".into();
    git(&scene.repo(), &["checkout", "-b", &scene.branch]);
    // The provider only knows the other branch, so stop before it.
    scene.save_answers = Some(("pushed", Ok(false)));
    assert_eq!(scene.open().await, Ending::Stopped);
    assert_eq!(scene.pushed().as_ref(), Some(&scene.commit));
    assert!(!scene.repo().join("pwned").exists());
    let merge = format!("branch.{}.merge", scene.branch);
    let merge = git(&scene.repo(), &["config", &merge]);
    assert_eq!(merge, format!("refs/heads/{}", scene.branch));
}

/// Each leaves the remote as it was, and never reaches the provider.
#[tokio::test]
async fn it_refuses_what_was_not_approved() {
    type Change = fn(&mut Scene);
    let cases: [(&str, Change); 13] = [
        ("the branch moved after the approval", |s| {
            git(&s.repo(), &["commit", "--allow-empty", "-m", "later"]);
        }),
        ("are not committed", |s| {
            std::fs::write(s.repo().join("a"), "changed").unwrap();
        }),
        ("are not committed", |s| {
            std::fs::write(s.repo().join("b"), "staged").unwrap();
            git(&s.repo(), &["add", "b"]);
        }),
        ("no longer on the branch", |s| {
            git(&s.repo(), &["checkout", "-b", "elsewhere"]);
        }),
        ("no longer on the branch", |s| {
            git(&s.repo(), &["checkout", "--detach"]);
        }),
        ("not the full id", |s| s.commit.truncate(12)),
        ("others build on", |s| s.branch = "main".into()),
        ("others build on", |s| s.branch = "master".into()),
        ("others build on", |s| s.target.base = BRANCH.into()),
        // Only the remote knows that it is the default there.
        ("others build on", |s| {
            git(
                &s.repo(),
                &["push", "origin", &format!("HEAD~1:refs/heads/{BRANCH}")],
            );
            let full = format!("refs/heads/{BRANCH}");
            git(&s.fake.remote, &["symbolic-ref", "HEAD", &full]);
        }),
        ("starts with a dash", |s| s.branch = "--mirror".into()),
        ("starts with a dash", |s| s.target.remote = "--all".into()),
        ("starts with a dash", |s| s.target.base = "-x".into()),
    ];
    for (why, change) in cases {
        let mut scene = Scene::new();
        change(&mut scene);
        let before = git(&scene.fake.remote, &["for-each-ref"]);
        refused_for(&scene.open().await, why);
        assert_eq!(git(&scene.fake.remote, &["for-each-ref"]), before, "{why}");
        assert!(scene.log().iter().all(|said| said == "pushing"), "{why}");
    }
}

/// Also when the remote is set up as a mirror, which forces every push.
#[tokio::test]
async fn it_never_forces() {
    for mirror in [false, true] {
        let scene = Scene::new();
        let theirs = scene.somebody_pushes();
        if mirror {
            git(&scene.repo(), &["config", "remote.origin.mirror", "true"]);
        }
        let why = if mirror { "mirror" } else { "rejected" };
        refused_for(&scene.open().await, why);
        assert_eq!(scene.pushed(), Some(theirs));
        assert_eq!(scene.fake.lists.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn a_hook_can_refuse_and_its_words_reach_the_owner_without_credentials() {
    let scene = Scene::new();
    scene.hook("echo 'no: https://bob:s3cret@example.com/x' >&2; exit 1");
    let ending = scene.open().await;
    refused_for(&ending, "no: https://***@example.com/x");
    assert!(!format!("{ending:?}").contains("s3cret"));
    assert_eq!(scene.pushed(), None);
    assert!(!scene.log().contains(&"list".to_string()));
}

/// Also when the commit is there already, from an earlier try.
#[tokio::test]
async fn a_refusal_stands_when_the_commit_was_there_before() {
    let scene = Scene::new();
    git(&scene.repo(), &["push", "origin", BRANCH]);
    scene.hook("echo no >&2; exit 1");
    refused_for(&scene.open().await, "no");
    assert_eq!(scene.fake.lists.load(Ordering::SeqCst), 0);
}

/// Nobody can answer it here: there is no input and no terminal. The tests may
/// have none either, so what counts is that the hook is not in their session.
#[tokio::test]
async fn a_hook_that_asks_gets_no_answer() {
    let scene = Scene::new();
    scene.hook(
        "echo $$ > .git/new; mv .git/new .git/pid\n\
         while [ -d .git ] && [ ! -e .git/go ]; do sleep 0.05; done\n\
         (: < /dev/tty) 2>/dev/null && exit 0; echo no terminal >&2; exit 1",
    );
    let file = scene.repo().join(".git/pid");
    let looks = async {
        let began = Instant::now();
        while !file.exists() {
            assert!(began.elapsed() < SOON, "the hook never ran");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let hook = std::fs::read_to_string(&file).unwrap();
        // SAFETY: `getsid` takes no pointers.
        let sessions = unsafe { [libc::getsid(hook.trim().parse().unwrap()), libc::getsid(0)] };
        std::fs::write(scene.repo().join(".git/go"), "").unwrap();
        sessions
    };
    let (ending, [hook, ours]) = tokio::join!(scene.open(), looks);
    refused_for(&ending, "no terminal");
    assert!(hook > 0 && hook != ours, "{hook} {ours}");
}

/// What a submodule has that nobody pushed is not this push's to send, or to
/// fail for.
#[tokio::test]
async fn a_submodule_is_not_pushed() {
    for setting in ["check", "on-demand", "only"] {
        let mut scene = Scene::new();
        let (repo, dir) = (scene.repo(), scene.dir.path());
        git(dir, &["init", "--bare", "-b", "main", "part.git"]);
        let part = dir.join("part.git");
        let part = part.to_str().unwrap();
        let file = ["-c", "protocol.file.allow=always"];
        git(dir, &["clone", part, "seed"]);
        let as_owner = ["-c", "user.name=O", "-c", "user.email=o@example.com"];
        let commit = [
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
        ];
        let commit = [&as_owner[..], &commit].concat();
        let seed = dir.join("seed");
        git(&seed, &["checkout", "-B", "main"]);
        git(&seed, &[&commit[..], &["one"]].concat());
        git(&seed, &["push", "origin", "main"]);
        git(
            &repo,
            &[&file[..], &["submodule", "add", part, "part"]].concat(),
        );
        git(&repo.join("part"), &[&commit[..], &["not pushed"]].concat());
        let before = git(Path::new(part), &["for-each-ref"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "with a part"]);
        git(&repo, &["config", "push.recurseSubmodules", setting]);
        scene.commit = git(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(scene.open().await, scene.done(1, true), "{setting}");
        assert_eq!(scene.pushed().as_ref(), Some(&scene.commit), "{setting}");
        assert_eq!(git(Path::new(part), &["for-each-ref"]), before, "{setting}");
    }
}

/// The time limit, and the owner who stops the run, end the push with all it
/// started.
#[tokio::test]
async fn a_push_that_hangs_is_ended() {
    for stopped in [false, true] {
        let mut scene = Scene::new();
        if !stopped {
            scene.limit = Duration::from_secs(3);
        }
        scene.hook("sleep 300 & echo $! > .git/new; mv .git/new .git/pid; wait");
        let file = scene.repo().join(".git/pid");
        let hangs = async {
            while !(stopped && file.exists()) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let ending = scene.open_with(&scene.gates, None, hangs).await;
        match stopped {
            true => assert_eq!(ending, Ending::Stopped),
            false => refused_for(&ending, "ended after 3 seconds"),
        }
        let pid = std::fs::read_to_string(&file).unwrap();
        gone(pid.trim().parse().unwrap()).await;
        assert_eq!(scene.pushed(), None);
    }
}

async fn gone(pid: u32) {
    let began = Instant::now();
    while pid_is_alive(pid) {
        assert!(began.elapsed() < SOON, "{pid} still runs");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// By the database or by the mark in the worktree.
#[tokio::test]
async fn nothing_of_an_untrusted_workspace_runs() {
    for marked in [false, true] {
        let mut scene = Scene::new();
        scene.hook("touch .git/ran");
        match marked {
            true => crate::code_trust::write_marker(&scene.repo()).unwrap(),
            false => scene.trust = CodeTrust::Untrusted,
        }
        refused_for(&scene.open().await, "not trusted");
        assert!(!scene.repo().join(".git/ran").exists());
        assert_eq!((scene.pushed(), scene.log()), (None, vec![]));
    }
}

#[tokio::test]
async fn an_open_pull_request_of_the_branch_is_used() {
    let scene = Scene::new();
    // Neither of these two is the branch's own open one.
    scene.fake.add(Some("f"), "closed draft", Some(false));
    scene.fake.add(None, "open", Some(false));
    scene.fake.add(Some("f"), "open", Some(true));
    assert_eq!(scene.open().await, scene.done(2, false));
    assert_eq!(scene.fake.creates(), 0);
    assert!(matches!(
        scene.saved.lock().unwrap().last().unwrap().step,
        Step::Created { .. }
    ));
}

/// What is closed, or belongs to a fork with a branch of the same name, is no
/// pull request of this branch.
#[tokio::test]
async fn others_do_not_count_as_the_branchs_own() {
    for (state, fork) in [
        ("closed", false),
        ("merged", false),
        ("closed draft", false),
        ("open", true),
    ] {
        let scene = Scene::new();
        scene.fake.add(Some("f"), state, Some(fork));
        assert_eq!(scene.open().await, scene.done(2, true), "{state}");
        assert_eq!(scene.fake.creates(), 1);
    }
}

/// It is there, but not at what the owner approved, or nobody can tell.
#[tokio::test]
async fn an_open_pull_request_at_another_commit_is_no_result() {
    let scene = Scene::new();
    scene.fake.add(Some("f00"), "open", Some(false));
    unknown_for(&scene.open().await, "is at f00, not at");
    assert_eq!(scene.fake.creates(), 0);

    let scene = Scene::new();
    scene.fake.add(None, "open", None);
    refused_for(&scene.open().await, "from a fork");
    assert_eq!(scene.fake.creates(), 0);
}

/// Somebody pushes in the very moment it is opened. Then it shows what nobody
/// approved, and that stays so however often the app is started.
#[tokio::test]
async fn a_new_pull_request_counts_once_it_is_at_the_pushed_commit() {
    let scene = Scene::new();
    let remote = scene.fake.remote.clone();
    let branch = format!("refs/heads/{BRANCH}");
    let moves = {
        let (remote, branch) = (remote.clone(), branch.clone());
        move || {
            let tree = format!("{branch}^{{tree}}");
            let commit = ["commit-tree", &tree, "-p", &branch, "-m", "theirs"];
            let as_other = ["-c", "user.name=O", "-c", "user.email=o@example.com"];
            let theirs = git(&remote, &[&as_other[..], &commit].concat());
            git(&remote, &["update-ref", &branch, &theirs]);
        }
    };
    *scene.fake.on_create.lock().unwrap() = Some(Box::new(moves));
    for ending in [scene.open().await, scene.restart().await] {
        let Ending::Unknown { reason } = ending else {
            panic!("{ending:?}");
        };
        assert_eq!(reason.code, code::AT_OTHER_COMMIT);
        assert!(reason.text.contains("https://example.test/1"), "{reason:?}");
        assert!(!scene.log().contains(&"created".to_string()));
    }
    git(&remote, &["update-ref", &branch, &scene.commit]);
    let lists = scene.fake.lists.load(Ordering::SeqCst);
    assert_eq!(scene.restart().await, scene.done(1, true));
    assert_eq!(scene.fake.lists.load(Ordering::SeqCst), lists);
    assert_eq!(scene.fake.creates(), 1);
}

/// The gate remembers the last one for a while, in case the provider's list is
/// behind. One that is over is not open again because of that.
#[tokio::test]
async fn one_that_was_just_closed_is_not_taken_for_an_open_one() {
    for over in ["closed", "merged"] {
        let scene = Scene::new();
        assert_eq!(scene.open().await, scene.done(1, true));
        scene.fake.becomes(1, over);
        assert_eq!(scene.open().await, scene.done(2, true), "{over}");
        assert_eq!((scene.fake.creates(), scene.fake.open()), (2, 1), "{over}");
    }
}

/// Then none is open, and a retry need not look for one.
#[tokio::test]
async fn a_clear_no_opens_nothing() {
    for (create, why) in [
        (Create::Refuses, "No commits between main and feat/auth"),
        (Create::Unsupported, "not supported"),
    ] {
        let scene = Scene::new();
        *scene.fake.create.lock().unwrap() = create;
        let ending = scene.open().await;
        refused_for(&ending, why);
        let Ending::Refused { reason } = ending else {
            unreachable!()
        };
        assert_eq!(reason.code, code::PROVIDER_REFUSED);
        assert_eq!(scene.fake.creates(), 1);
    }
}

// ----- a remote that is pushed to elsewhere -----

impl Scene {
    /// The pushes go to a repository of their own, and the provider looks at
    /// that one. What is fetched from stays.
    fn pushes_elsewhere(&mut self, how: &str) -> PathBuf {
        let fetched = self.fake.remote.clone();
        let other = self.dir.path().join("pushed.git");
        git(
            self.dir.path(),
            &["init", "--bare", "-b", "main", "pushed.git"],
        );
        let (from, to) = (fetched.to_str().unwrap(), other.to_str().unwrap());
        let repo = self.repo();
        git(&repo, &["push", to, "main"]);
        match how {
            "pushurl" => git(&repo, &["remote", "set-url", "--push", "origin", to]),
            _ => git(&repo, &["config", &format!("url.{to}.pushInsteadOf"), from]),
        };
        self.fake.remote = other;
        fetched
    }
}

/// What the repository that is pushed to says is what counts.
#[tokio::test]
async fn the_remote_is_asked_where_the_push_goes() {
    let full = format!("refs/heads/{BRANCH}");
    for how in ["pushurl", "pushInsteadOf"] {
        let mut scene = Scene::new();
        let fetched = scene.pushes_elsewhere(how);
        assert_eq!(scene.open().await, scene.done(1, true), "{how}");
        assert_eq!(scene.pushed().as_ref(), Some(&scene.commit));
        assert_eq!(git(&fetched, &["for-each-ref", &full]), "");

        // After a crash it is there that the commit has to be.
        let mut scene = Scene::new();
        scene.pushes_elsewhere(how);
        scene.fake.list_hangs.store(true, Ordering::SeqCst);
        scene.crash_when_it_hangs().await;
        scene.fake.list_hangs.store(false, Ordering::SeqCst);
        assert_eq!(scene.restart().await, scene.done(1, true), "{how}");

        // Only there it is the default branch.
        let mut scene = Scene::new();
        scene.pushes_elsewhere(how);
        let to = scene.fake.remote.to_str().unwrap();
        git(&scene.repo(), &["push", to, &format!("HEAD~1:{full}")]);
        git(&scene.fake.remote, &["symbolic-ref", "HEAD", &full]);
        let before = scene.pushed();
        refused_for(&scene.open().await, "others build on");
        assert_eq!(scene.pushed(), before, "{how}");

        // The commit gets there, and the push fails all the same.
        let mut scene = Scene::new();
        scene.pushes_elsewhere(how);
        let to = scene.fake.remote.display().to_string();
        scene.hook(&format!("git push --no-verify '{to}' HEAD:{full}; exit 1"));
        assert_eq!(scene.open().await, scene.done(1, true), "{how}");
    }
}

/// One of them could take it and another not.
#[tokio::test]
async fn several_addresses_to_push_to_are_refused() {
    let mut scene = Scene::new();
    let fetched = scene.pushes_elsewhere("pushurl");
    let more = fetched.to_str().unwrap();
    git(
        &scene.repo(),
        &["remote", "set-url", "--push", "--add", "origin", more],
    );
    let Ending::Refused { reason } = scene.open().await else {
        panic!("it pushed")
    };
    assert_eq!(reason.code, code::SEVERAL_PUSH_URLS);
    assert_eq!((scene.pushed(), scene.log()), (None, vec![]));
}

#[tokio::test]
async fn nothing_is_created_when_the_provider_cannot_be_asked() {
    let scene = Scene::new();
    scene.fake.lists_fail.store(1, Ordering::SeqCst);
    refused_for(&scene.open().await, "no network");
    assert_eq!((scene.fake.creates(), scene.fake.open()), (0, 0));
}

/// The one create there is, whatever became of it.
#[tokio::test]
async fn after_a_lost_answer_it_looks_and_never_creates_again() {
    let scene = Scene::new();
    *scene.fake.create.lock().unwrap() = Create::LosesAnswer;
    assert_eq!(scene.open().await, scene.done(1, false));
    assert_eq!((scene.fake.creates(), scene.fake.open()), (1, 1));

    let scene = Scene::new();
    *scene.fake.create.lock().unwrap() = Create::Fails;
    unknown_for(&scene.open().await, "none from this branch was found");
    assert_eq!(scene.fake.creates(), 1);

    // The first list works, and none after it.
    let mut scene = Scene::new();
    *scene.fake.create.lock().unwrap() = Create::HangsAfter;
    let fails = async {
        scene.fake.hangs.notified().await;
        scene.fake.lists_fail.store(u32::MAX, Ordering::SeqCst);
    };
    tokio::select! {
        ending = scene.open() => panic!("{ending:?}"),
        () = fails => {}
    }
    scene.gates = PullRequestGates::default();
    unknown_for(&scene.restart().await, "may have been opened");
    assert_eq!(scene.fake.creates(), 1);
}

#[tokio::test]
async fn a_cancelled_one_does_nothing_more() {
    let scene = Scene::new();
    let ending = scene.open_with(&scene.gates, None, async {}).await;
    assert_eq!(ending, Ending::Stopped);
    assert_eq!((scene.pushed(), scene.fake.creates()), (None, 0));

    // While it looks.
    let scene = Scene::new();
    scene.fake.list_hangs.store(true, Ordering::SeqCst);
    let hangs = scene.fake.hangs.notified();
    let ending = scene.open_with(&scene.gates, None, hangs).await;
    assert_eq!(ending, Ending::Stopped);
    assert_eq!(scene.fake.creates(), 0);
}

/// The caller stops it in the middle of a create, and still learns which pull
/// request there is now.
#[tokio::test]
async fn a_create_on_its_way_is_waited_for() {
    let scene = Scene::new();
    *scene.fake.create.lock().unwrap() = Create::AnswersLate(1);
    let creating = scene.fake.hangs.notified();
    let ending = scene.open_with(&scene.gates, None, creating).await;
    assert_eq!(ending, scene.done(1, true));
}

/// An act whose progress is not safe does not begin.
#[tokio::test]
async fn nothing_begins_before_it_is_saved() {
    for (step, pushed) in [("pushing", false), ("creating", true)] {
        for (answer, ending) in [
            (Ok(false), None),
            (Err("disk full".to_string()), Some("disk full")),
        ] {
            let mut scene = Scene::new();
            scene.save_answers = Some((step, answer));
            let said = scene.open().await;
            match ending {
                None => assert_eq!(said, Ending::Stopped),
                Some(why) => refused_for(&said, why),
            }
            assert_eq!(scene.pushed().is_some(), pushed);
            assert_eq!(scene.fake.creates(), 0);
        }
    }
}

/// Wherever the app closes, the next start ends with one pull request, and the
/// start after that does not ask anybody.
#[tokio::test]
async fn every_crash_ends_in_one_pull_request() {
    for (crash, creates) in [
        ("after the push, before it is saved", 1),
        ("after the push", 1),
        ("in the create, before the provider has it", 2),
        ("in the create, once the provider has it", 1),
        ("after the create", 1),
    ] {
        let mut scene = Scene::new();
        match crash {
            "after the push, before it is saved" => {
                scene.save_answers = Some(("pushed", Err("gone".into())));
                refused_for(&scene.open().await, "gone");
                scene.save_answers = None;
            }
            "after the push" => {
                scene.fake.list_hangs.store(true, Ordering::SeqCst);
                scene.crash_when_it_hangs().await;
                scene.fake.list_hangs.store(false, Ordering::SeqCst);
            }
            "after the create" => assert_eq!(scene.open().await, scene.done(1, true)),
            _ => {
                let hangs = match creates {
                    2 => Create::HangsBefore,
                    _ => Create::HangsAfter,
                };
                *scene.fake.create.lock().unwrap() = hangs;
                scene.crash_when_it_hangs().await;
                *scene.fake.create.lock().unwrap() = Create::Answers;
            }
        }
        assert_eq!(scene.pushed().as_ref(), Some(&scene.commit), "{crash}");
        let ending = scene.restart().await;
        let found = crash.ends_with("has it") && creates == 1;
        assert_eq!(ending, scene.done(1, !found), "{crash}");
        assert_eq!(scene.fake.creates(), creates, "{crash}");
        assert_eq!(scene.fake.open(), 1, "{crash}");

        let asked = scene.log().len();
        assert_eq!(scene.restart().await, ending, "{crash}");
        assert_eq!(scene.log().len(), asked, "{crash}");
    }
}

/// What the provider shows of it a moment later.
#[tokio::test]
async fn a_restart_looks_more_than_once_for_what_may_be_there() {
    let scene = Scene::new();
    *scene.fake.create.lock().unwrap() = Create::HangsBefore;
    scene.crash_when_it_hangs().await;
    // Going on to create one would be refused now, so only a look can find it.
    git(&scene.repo(), &["commit", "--allow-empty", "-m", "later"]);
    let lists = scene.fake.lists.load(Ordering::SeqCst);
    let arrives = async {
        while scene.fake.lists.load(Ordering::SeqCst) == lists {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        scene.fake.add(None, "open", Some(false));
    };
    let (ending, ()) = tokio::join!(scene.restart(), arrives);
    assert_eq!(ending, scene.done(1, false));
    assert_eq!(scene.fake.creates(), 1);
}

/// Progress about another commit is about another pull request.
#[tokio::test]
async fn progress_of_another_commit_does_not_count() {
    let mut scene = Scene::new();
    assert_eq!(scene.open().await, scene.done(1, true));
    git(&scene.repo(), &["commit", "--allow-empty", "-m", "fixed"]);
    scene.commit = git(&scene.repo(), &["rev-parse", "HEAD"]);
    assert_eq!(scene.restart().await, scene.done(1, false));
    assert_eq!(scene.pushed().as_ref(), Some(&scene.commit));
}

/// Nobody approved what a pull request would show now.
#[tokio::test]
async fn nothing_is_opened_when_the_remote_moved_since_the_push() {
    let scene = Scene::new();
    scene.fake.list_hangs.store(true, Ordering::SeqCst);
    scene.crash_when_it_hangs().await;
    scene.fake.list_hangs.store(false, Ordering::SeqCst);
    let theirs = scene.somebody_pushes();
    refused_for(&scene.restart().await, "no longer at");
    assert_eq!((scene.pushed(), scene.fake.creates()), (Some(theirs), 0));
}

/// A push an earlier start left behind does not go on beside the new one, and
/// one of a run that is stopped does not go on at all.
#[tokio::test]
async fn a_leftover_push_is_ended() {
    for then in ["goes on", "is refused", "is stopped"] {
        let scene = Scene::new();
        let mut left = crate::process::command("sleep");
        let mut left = left
            .arg("300")
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = left.id().unwrap();
        let process = GitProcess {
            pid,
            started: crate::process_tree::start_id(pid).unwrap(),
        };
        let before = Progress {
            commit: scene.commit.clone(),
            branch: BRANCH.into(),
            step: Step::Pushing {
                process: Some(process),
            },
        };
        let ends = async {
            match then {
                "is stopped" => return end_leftover(&before).await,
                "is refused" => {
                    git(&scene.repo(), &["checkout", "--detach"]);
                }
                _ => {}
            }
            scene.saved.lock().unwrap().push(before);
            let ending = scene.restart().await;
            match then {
                "goes on" => assert_eq!(ending, scene.done(1, true)),
                _ => refused_for(&ending, "no longer on the branch"),
            }
        };
        let (_, waited) = tokio::join!(ends, tokio::time::timeout(SOON, left.wait()));
        assert!(!waited.expect("it is ended").unwrap().success());
    }
}

/// In one app they wait for each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_at_once_open_one_pull_request() {
    let scene = Scene::new();
    // Time enough for the other one to look, if nothing held it back.
    *scene.fake.create.lock().unwrap() = Create::AnswersLate(2);
    let (a, b) = tokio::join!(scene.open(), scene.open());
    for ending in [&a, &b] {
        let Ending::Done { pull_request } = ending else {
            panic!("{a:?} {b:?}");
        };
        assert_eq!(pull_request.number, 1);
    }
    assert_eq!((scene.fake.creates(), scene.fake.open()), (1, 1));
}

/// Without a gate between them, both find nothing and both try. The provider
/// takes one, and the other finds it.
#[tokio::test]
async fn two_that_know_nothing_of_each_other_end_with_one_pull_request() {
    let mut scene = Scene::new();
    scene.fake.refuses_second = true;
    scene.fake.together = Some(Barrier::new(2));
    let other = PullRequestGates::default();
    let never = std::future::pending;
    let (a, b) = tokio::join!(
        scene.open_with(&scene.gates, None, never()),
        scene.open_with(&other, None, never()),
    );
    let (first, second) = (scene.done(1, true), scene.done(1, false));
    assert!(
        [&a, &b].contains(&&first) && [&a, &b].contains(&&second),
        "{a:?} {b:?}"
    );
    assert_eq!((scene.fake.creates(), scene.fake.open()), (2, 1));
}

/// The approval counts until the provider is asked to open one.
#[tokio::test]
async fn an_approval_that_ends_on_the_way_opens_nothing() {
    for (step, pushed) in [("pushing", false), ("pushed", true), ("creating", true)] {
        let mut scene = Scene::new();
        scene.approved_until = Some(step);
        let ending = scene.open().await;
        let Ending::Refused { reason } = ending else {
            panic!("{step}: {ending:?}");
        };
        assert_eq!(reason.code, code::APPROVAL_OUTDATED, "{step}");
        assert_eq!(scene.pushed().is_some(), pushed, "{step}");
        assert_eq!(scene.fake.creates(), 0, "{step}");
    }
}

#[tokio::test]
async fn a_target_is_a_remote_and_a_branch_there() {
    let scene = Scene::new();
    let repo = scene.repo();
    git(&repo, &["remote", "add", "team/web", "nowhere"]);
    git(&repo, &["remote", "add", "team", "nowhere"]);
    let path = repo.to_str().unwrap();
    let worktree = scene.worktree(path);
    for (remote, base, expected) in [
        (None, "main", Ok(("origin", "main"))),
        (None, "origin/release/2", Ok(("origin", "release/2"))),
        (None, "refs/remotes/origin/main", Ok(("origin", "main"))),
        (Some("origin"), "feat/x", Ok(("origin", "feat/x"))),
        (Some("team/web"), "team/web/main", Ok(("team/web", "main"))),
        (
            Some("team"),
            "team/web/main",
            Err("on the remote `team/web`"),
        ),
        (Some("gone"), "main", Err("no remote `gone`")),
        (None, "origin/-x", Err("starts with a dash")),
    ] {
        let target = worktree.push_target(remote, base).await;
        match (target, expected) {
            (Ok(target), Ok(expected)) => {
                assert_eq!((target.remote.as_str(), target.base.as_str()), expected);
            }
            (Err(PushError::Refused { text: why, .. }), Err(expected)) => {
                assert!(why.contains(expected), "{why}");
            }
            (target, _) => panic!("{remote:?} {base}: {target:?}"),
        }
    }
    git(&repo, &["remote", "remove", "team"]);
    for name in ["team/web", "origin"] {
        git(&repo, &["remote", "remove", name]);
    }
    let none = worktree.push_target(None, "main").await.unwrap_err();
    assert!(
        matches!(none, PushError::Refused { text, .. } if text.contains("no remote to push to"))
    );
}

/// Later versions read what this one saved.
#[test]
fn what_is_saved_keeps_its_form() {
    let pull_request = OpenedPullRequest {
        number: 7,
        url: "u".into(),
        commit: "c".into(),
        created: true,
    };
    let opened = json!({"number": 7, "url": "u", "commit": "c", "created": true});
    let process = GitProcess {
        pid: 5,
        started: "s".into(),
    };
    for (step, saved) in [
        (
            Step::Pushing {
                process: Some(process),
            },
            json!({"step": "pushing", "process": {"pid": 5, "started": "s"}}),
        ),
        (Step::Pushing { process: None }, json!({"step": "pushing"})),
        (Step::Pushed, json!({"step": "pushed"})),
        (Step::Creating, json!({"step": "creating"})),
        (
            Step::Opened {
                pull_request: pull_request.clone(),
            },
            json!({"step": "opened", "pull_request": opened}),
        ),
        (
            Step::Created {
                pull_request: pull_request.clone(),
            },
            json!({"step": "created", "pull_request": opened}),
        ),
    ] {
        let mut saved = saved;
        saved["commit"] = json!("c");
        saved["branch"] = json!("b");
        let progress = Progress {
            commit: "c".into(),
            branch: "b".into(),
            step,
        };
        assert_eq!(serde_json::from_value::<Progress>(saved).unwrap(), progress);
        let again = serde_json::to_string(&progress).unwrap();
        assert_eq!(serde_json::from_str::<Progress>(&again).unwrap(), progress);
    }
    for (ending, saved) in [
        (
            Ending::Done { pull_request },
            json!({"type": "done", "pull_request": opened}),
        ),
        (
            unknown("c", "why"),
            json!({"type": "unknown", "reason": {"code": "c", "text": "why"}}),
        ),
        (
            refused("c", "why"),
            json!({"type": "refused", "reason": {"code": "c", "text": "why"}}),
        ),
        (Ending::Stopped, json!({"type": "stopped"})),
    ] {
        assert_eq!(serde_json::to_value(&ending).unwrap(), saved);
        assert_eq!(serde_json::from_value::<Ending>(saved).unwrap(), ending);
    }
}
