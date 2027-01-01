//! A provider that only lives in tests, and counts. What its pull requests are
//! at is read from a real bare repository.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Barrier, Notify};

use crate::plugin_runtime::PluginError;
use crate::plugin_runtime::host_api::WorkspaceInfo;
use crate::process::std_command;
use crate::scm::workspace_pr::ScmOperations;

pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let done = std_command("git").args(args).current_dir(dir).output();
    let done = done.unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().into()
}

/// What a create does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Create {
    Answers,
    /// It is made, and the answer is lost.
    LosesAnswer,
    /// It never gets there.
    Fails,
    /// The provider says no.
    Refuses,
    /// The plugin has no such operation.
    Unsupported,
    /// It is made, and no answer ever comes.
    HangsAfter,
    HangsBefore,
    /// It answers, but only once this many pushes are saved, and a little later.
    AnswersLate(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignIn {
    Done,
    Missing,
    NeverAnswers,
    Fails,
    SaysAuth(&'static str),
}

fn signed_out(said: &str) -> PluginError {
    PluginError::CliAuthError {
        cli: "gh".into(),
        said: said.into(),
    }
}

pub(crate) struct Pr {
    number: u64,
    branch: String,
    /// `None` follows the branch on the remote.
    head: Option<String>,
    state: &'static str,
    fork: Option<bool>,
}

pub(crate) struct Fake {
    pub(crate) remote: PathBuf,
    /// The only one that pull requests come from.
    branch: String,
    /// Nobody is signed in, or asking that takes for ever.
    pub(crate) sign_in: Mutex<SignIn>,
    pub(crate) prs: Mutex<Vec<Pr>>,
    pub(crate) create: Mutex<Create>,
    /// How many of the next lists fail.
    pub(crate) lists_fail: AtomicU32,
    /// As the real ones do.
    pub(crate) refuses_second: bool,
    /// The first two lists wait for each other.
    pub(crate) together: Option<Barrier>,
    pub(crate) lists: AtomicU32,
    pub(crate) list_hangs: AtomicBool,
    /// Something hangs now.
    pub(crate) hangs: Notify,
    pub(crate) log: Arc<Mutex<Vec<String>>>,
    /// The title and body of every create.
    pub(crate) texts: Mutex<Vec<(String, String)>>,
    /// Happens once, after one was made and before the answer.
    pub(crate) on_create: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Fake {
    pub(crate) fn new(remote: &Path, branch: &str) -> Self {
        Self {
            remote: remote.into(),
            branch: branch.into(),
            sign_in: Mutex::new(SignIn::Done),
            prs: Mutex::default(),
            create: Mutex::new(Create::Answers),
            lists_fail: AtomicU32::new(0),
            refuses_second: false,
            together: None,
            lists: AtomicU32::new(0),
            list_hangs: AtomicBool::new(false),
            hangs: Notify::new(),
            log: Arc::default(),
            texts: Mutex::default(),
            on_create: Mutex::default(),
        }
    }

    pub(crate) fn add(&self, head: Option<&str>, state: &'static str, fork: Option<bool>) -> u64 {
        let mut prs = self.prs.lock().unwrap();
        let number = prs.len() as u64 + 1;
        prs.push(Pr {
            number,
            branch: self.branch.clone(),
            head: head.map(Into::into),
            state,
            fork,
        });
        number
    }

    fn row(&self, pr: &Pr, whole: bool) -> Value {
        let mut row = json!({
            "number": pr.number, "title": "t", "url": format!("https://example.test/{}", pr.number),
            "author": "a", "branch": pr.branch, "base": "main", "draft": false,
            "state": if pr.state == "closed draft" { "draft" } else { pr.state },
        });
        if whole {
            let head = pr.head.clone().unwrap_or_else(|| {
                let full = format!("refs/heads/{}", pr.branch);
                git(&self.remote, &["rev-parse", &full])
            });
            row["head_sha"] = json!(head);
            row["is_fork"] = json!(pr.fork);
            row["is_open"] = json!(matches!(pr.state, "open" | "draft"));
        }
        row
    }

    fn signed_in(&self) -> SignIn {
        *self.sign_in.lock().unwrap()
    }

    pub(crate) fn creates(&self) -> usize {
        let log = self.log.lock().unwrap();
        log.iter().filter(|said| *said == "create").count()
    }

    /// The owner closes it, or it is merged.
    pub(crate) fn becomes(&self, number: u64, state: &'static str) {
        self.prs.lock().unwrap()[number as usize - 1].state = state;
    }

    pub(crate) fn open(&self) -> usize {
        let prs = self.prs.lock().unwrap();
        prs.iter().filter(|pr| pr.state == "open").count()
    }

    async fn hang(&self) -> ! {
        self.hangs.notify_one();
        std::future::pending().await
    }
}

impl ScmOperations for Fake {
    async fn call(
        &self,
        provider: &str,
        operation: &str,
        args: Value,
        _workspace: WorkspaceInfo,
    ) -> Result<Value, PluginError> {
        assert_eq!(provider, "fake");
        match operation {
            "list_pull_requests" => {
                self.log.lock().unwrap().push("list".into());
                let nth = self.lists.fetch_add(1, Ordering::SeqCst);
                if self.list_hangs.load(Ordering::SeqCst) {
                    self.hang().await;
                }
                if self.lists_fail.load(Ordering::SeqCst) > 0 {
                    self.lists_fail.fetch_sub(1, Ordering::SeqCst);
                    return Err(PluginError::ScriptError("gh failed: no network".into()));
                }
                let rows: Vec<Value> = {
                    let prs = self.prs.lock().unwrap();
                    prs.iter().rev().map(|pr| self.row(pr, false)).collect()
                };
                if let Some(together) = self.together.as_ref().filter(|_| nth < 2) {
                    together.wait().await;
                }
                // As Lua gives an empty list.
                Ok(if rows.is_empty() {
                    json!({})
                } else {
                    rows.into()
                })
            }
            "get_pull_request" => {
                let prs = self.prs.lock().unwrap();
                let pr = prs.iter().find(|pr| json!(pr.number) == args["number"]);
                Ok(self.row(pr.unwrap(), true))
            }
            "create_pull_request" => {
                self.log.lock().unwrap().push("create".into());
                assert_eq!(args["branch"], self.branch);
                assert_eq!(
                    (&args["base"], &args["draft"]),
                    (&json!("main"), &json!(false))
                );
                let text = |key: &str| args[key].as_str().unwrap().to_string();
                let texts = (text("title"), text("body"));
                self.texts.lock().unwrap().push(texts);
                let create = *self.create.lock().unwrap();
                if create == Create::HangsBefore {
                    self.hang().await;
                }
                if let Create::AnswersLate(pushes) = create {
                    self.hangs.notify_one();
                    let pushed = || {
                        let log = self.log.lock().unwrap();
                        log.iter().filter(|said| *said == "pushed").count()
                    };
                    while pushed() < pushes {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                if create == Create::Fails {
                    return Err(PluginError::Timeout);
                }
                if create == Create::Refuses {
                    let no = "gh failed: GraphQL: No commits between main and feat/auth";
                    return Err(signed_out(no));
                }
                if create == Create::Unsupported {
                    return Err(PluginError::OperationNotSupported(operation.into()));
                }
                // The remote must have the branch, or there is nothing to open.
                let full = format!("refs/heads/{}", self.branch);
                git(&self.remote, &["rev-parse", "--verify", &full]);
                if self.refuses_second && self.open() > 0 {
                    return Err(PluginError::ScriptError("gh failed: already exists".into()));
                }
                let number = self.add(None, "open", Some(false));
                if let Some(act) = self.on_create.lock().unwrap().take() {
                    act();
                }
                match create {
                    Create::HangsAfter => self.hang().await,
                    Create::LosesAnswer => Err(PluginError::Timeout),
                    _ => {
                        let prs = self.prs.lock().unwrap();
                        Ok(self.row(&prs[number as usize - 1], false))
                    }
                }
            }
            "current_user" => match self.signed_in() {
                SignIn::Done => Ok(json!({"login": "owner"})),
                SignIn::Missing => Err(signed_out("please run:  gh auth login")),
                // What the runtime takes for it, because of a word in it.
                SignIn::SaysAuth(said) => Err(signed_out(said)),
                SignIn::NeverAnswers => std::future::pending().await,
                SignIn::Fails => Err(PluginError::ScriptError("gh failed: no network".into())),
            },
            other => Err(PluginError::OperationNotSupported(other.into())),
        }
    }
}
