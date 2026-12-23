//! Pull request reviews and "Allow for this workspace" in the UI: what the
//! backend last reported, folded in from [`ReviewUpdate`] and
//! [`TrustUpdate`].

use std::collections::{HashMap, HashSet, VecDeque};

use claudette::ops::review_changes::{ListedPr, ReviewChange};
use claudette::ops::review_runs::ReviewLinkView;
use claudette::ops::review_workspace::ReviewOutcome;

use crate::backend::Command;
use crate::backend::code_trust::{AllowRequest, TrustUpdate};
use crate::backend::review::{
    ReviewCmd, ReviewRequest, ReviewSettingsInfo, ReviewStarted, ReviewUpdate,
};
use crate::state::AppState;

#[derive(Debug, Default)]
pub struct ReviewState {
    /// Reviews being started, by repository and pull request number.
    pub starting: HashSet<(String, u64)>,
    /// How the last start of each went, until the next one.
    pub started: HashMap<(String, u64), Result<Box<ReviewStarted>, String>>,
    /// By repository: reviewed pull requests that gained commits since.
    pub changes: HashMap<String, Vec<ReviewChange>>,
    /// By repository.
    pub settings: HashMap<String, Result<Box<ReviewSettingsInfo>, String>>,
    /// The commit each untrusted workspace is on, once asked for.
    pub heads: HashMap<String, Result<String, String>>,
    /// Workspaces being allowed.
    pub allowing: HashSet<String>,
    /// The CLI waits for the user's answer.
    pub request: Option<AllowRequest>,
    /// Why allowing a workspace from its banner failed.
    pub allow_errors: HashMap<String, String>,
    /// By repository: the last failed save of its settings.
    pub settings_error: HashMap<String, String>,
    /// By repository with a settings write on its way: the writes waiting
    /// for it. One at a time, or a slower one could land last.
    pub settings_writes: HashMap<String, VecDeque<ReviewCmd>>,
    /// By repository: bumped when a settings write is sent or answered. A
    /// load asked before that may have read what the write replaced.
    pub settings_generation: HashMap<String, u64>,
    /// By repository: the latest ask for new-commit counts.
    pub changes_generation: HashMap<String, u64>,
    /// Reviews waiting for the one dialog to ask for required inputs.
    pub waiting_inputs: VecDeque<ReviewRequest>,
    /// When each start came to nothing (Unix ms).
    pub failed_at: HashMap<(String, u64), i64>,
    /// Review workspaces whose setup script was not run.
    pub setup_skipped: HashSet<String>,
    /// The workspace whose commit was asked for and not answered yet.
    pub head_asked: Option<String>,
    /// The CLI's request being answered.
    pub answering: Option<String>,
    /// Why allowing it failed; the dialog stays to say so.
    pub request_error: Option<String>,
}

/// Send `command`, a write of one repository's review settings, after the
/// one before it has been answered.
pub fn write_settings(s: &mut AppState, repo: &str, command: ReviewCmd) {
    *s.reviews
        .settings_generation
        .entry(repo.to_owned())
        .or_default() += 1;
    match s.reviews.settings_writes.get_mut(repo) {
        Some(waiting) => waiting.push_back(command),
        None => {
            s.reviews
                .settings_writes
                .insert(repo.to_owned(), VecDeque::new());
            s.send(Command::Review(command));
        }
    }
}

/// Send `command`, a review start, once the repository's settings writes have
/// landed: it reads them.
pub fn send_after_writes(s: &mut AppState, repo: &str, command: ReviewCmd) {
    match s.reviews.settings_writes.get_mut(repo) {
        Some(waiting) => waiting.push_back(command),
        None => s.send(Command::Review(command)),
    }
}

pub fn load_settings(s: &mut AppState, repo: &str) {
    let generation = s.reviews.settings_generation.get(repo);
    let generation = generation.copied().unwrap_or(0);
    s.send(Command::Review(ReviewCmd::LoadSettings {
        repo_id: repo.to_owned(),
        generation,
    }));
}

pub fn ask_changes(s: &mut AppState, repo: &str, pull_requests: Vec<ListedPr>) {
    let generation = s
        .reviews
        .changes_generation
        .entry(repo.to_owned())
        .or_default();
    *generation += 1;
    let generation = *generation;
    s.send(Command::Review(ReviewCmd::Changes {
        repo_id: repo.to_owned(),
        pull_requests,
        generation,
    }));
}

/// A write was answered: what waited for it goes out, up to the next write.
fn written(s: &mut AppState, repo: &str, error: Option<&str>) {
    *s.reviews
        .settings_generation
        .entry(repo.to_owned())
        .or_default() += 1;
    let Some(mut waiting) = s.reviews.settings_writes.remove(repo) else {
        return;
    };
    // A review would start with settings other than the ones just chosen.
    if let Some(error) = error {
        let message = crate::i18n::tf("settings", "repo_review_save_failed", &[("error", &error)]);
        let mut held = Vec::new();
        waiting.retain(|command| match command {
            ReviewCmd::Start(request) => {
                held.push(request.number);
                false
            }
            _ => true,
        });
        for number in held {
            apply_review(
                s,
                ReviewUpdate::Started {
                    repo_id: repo.to_owned(),
                    number,
                    result: Err(message.clone()),
                },
            );
        }
    }
    while let Some(next) = waiting.pop_front() {
        let write = !matches!(next, ReviewCmd::Start(_));
        s.send(Command::Review(next));
        if write {
            s.reviews.settings_writes.insert(repo.to_owned(), waiting);
            return;
        }
    }
}

fn set_link(s: &mut AppState, link: ReviewLinkView) {
    let links = s.scm.links.entry(link.repo_id.clone()).or_default();
    links.retain(|l| l.workspace_id != link.workspace_id);
    links.push(link);
}

pub fn apply_review(s: &mut AppState, update: ReviewUpdate) {
    match update {
        ReviewUpdate::Started {
            repo_id,
            number,
            result,
        } => {
            let key = (repo_id, number);
            s.reviews.starting.remove(&key);
            let failed = match &result {
                Ok(started) => {
                    if started.setup_skipped {
                        s.reviews.setup_skipped.insert(started.workspace.id.clone());
                    }
                    set_link(s, started.link.clone());
                    started.outcome == ReviewOutcome::AlreadyRunning
                }
                Err(_) => true,
            };
            if failed {
                let now = chrono::Utc::now().timestamp_millis();
                s.reviews.failed_at.insert(key.clone(), now);
            }
            s.reviews.started.insert(key, result);
        }
        ReviewUpdate::Link(link) => set_link(s, *link),
        ReviewUpdate::Changes {
            repo_id,
            generation,
            result,
        } => match result {
            // A slower, older ask.
            _ if s.reviews.changes_generation.get(&repo_id) != Some(&generation) => {}
            Ok(changes) => {
                s.reviews.changes.insert(repo_id, changes);
            }
            // The rows keep what they show.
            Err(error) => {
                tracing::debug!(target: "claudette::egui", %error, "review changes");
            }
        },
        ReviewUpdate::Settings {
            repo_id,
            write,
            generation,
            result,
        } => {
            if write {
                written(s, &repo_id, result.as_ref().err().map(String::as_str));
            } else {
                let now = s.reviews.settings_generation.get(&repo_id);
                if generation != now.copied().unwrap_or(0) {
                    return;
                }
            }
            match result {
                // A failed save keeps the form it was made in.
                Err(error) if matches!(s.reviews.settings.get(&repo_id), Some(Ok(_))) => {
                    s.reviews.settings_error.insert(repo_id, error);
                }
                result => {
                    s.reviews.settings_error.remove(&repo_id);
                    s.reviews.settings.insert(repo_id, result);
                }
            }
        }
    }
}

pub fn apply_trust(s: &mut AppState, update: TrustUpdate) {
    match update {
        TrustUpdate::Head {
            workspace_id,
            result,
        } => {
            s.reviews.head_asked.take_if(|id| *id == workspace_id);
            s.reviews.heads.insert(workspace_id, result);
        }
        TrustUpdate::Allowed {
            workspace_id,
            result,
        } => {
            s.reviews.allowing.remove(&workspace_id);
            // Asked for again: it may have failed because of a new commit.
            s.reviews.heads.remove(&workspace_id);
            if let Err(error) = result {
                s.reviews.allow_errors.insert(workspace_id, error);
            }
        }
        TrustUpdate::Changed {
            workspace_id,
            code_trust,
        } => {
            s.reviews.heads.remove(&workspace_id);
            if let Some(ws) = s.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                ws.code_trust = code_trust;
            }
        }
        TrustUpdate::Requested(request) => {
            s.reviews.request = Some(request);
            s.reviews.request_error = None;
            s.reviews.answering = None;
        }
        // While an answer is on its way, or has failed, the dialog stays to
        // say how it went.
        TrustUpdate::RequestClosed { request_id } => {
            if s.reviews.answering.as_ref() != Some(&request_id) {
                s.reviews.request.take_if(|r| r.request_id == request_id);
            }
        }
        TrustUpdate::Answered {
            request_id,
            result: Ok(_),
        } => {
            s.reviews.request.take_if(|r| r.request_id == request_id);
        }
        TrustUpdate::Answered {
            request_id,
            result: Err(error),
        } => {
            if s.reviews
                .request
                .as_ref()
                .is_some_and(|r| r.request_id == request_id)
            {
                s.reviews.request_error = Some(error);
            }
        }
    }
}

/// Settings the backend stored: what an open composer shows follows.
pub fn settings_written(s: &mut AppState, changes: Vec<(String, Option<String>)>) {
    for (key, value) in changes {
        match value {
            Some(value) => s.settings.insert(key, value),
            None => s.settings.remove(&key),
        };
    }
    for (cs, composer) in &mut s.composers {
        if !composer.dirty_options {
            composer.options = crate::backend::TurnOptions::for_composer(&s.settings, cs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::workspace;
    use claudette::model::CodeTrust;

    #[test]
    fn a_changed_gate_reaches_the_row() {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        s.reviews.heads.insert("w".into(), Ok("old".into()));
        apply_trust(
            &mut s,
            TrustUpdate::Changed {
                workspace_id: "w".into(),
                code_trust: CodeTrust::Untrusted,
            },
        );
        assert!(s.workspaces[0].code_trust.is_untrusted());
        assert!(s.reviews.heads.is_empty());
    }

    #[test]
    fn a_failed_answer_stays_however_the_close_arrives() {
        for close_first in [true, false] {
            let mut s = AppState::default();
            apply_trust(
                &mut s,
                TrustUpdate::Requested(AllowRequest {
                    request_id: "r1".into(),
                    workspace_id: "w".into(),
                    workspace_name: "review-7".into(),
                    head_sha: "abc".into(),
                }),
            );
            s.reviews.answering = Some("r1".into());
            let close = TrustUpdate::RequestClosed {
                request_id: "r1".into(),
            };
            let failed = TrustUpdate::Answered {
                request_id: "r1".into(),
                result: Err("the commit moved".into()),
            };
            let (first, second) = if close_first {
                (close, failed)
            } else {
                (failed, close)
            };
            apply_trust(&mut s, first);
            apply_trust(&mut s, second);
            assert!(s.reviews.request.is_some());
            assert_eq!(s.reviews.request_error.as_deref(), Some("the commit moved"));
        }
    }

    #[test]
    fn settings_writes_go_one_at_a_time_in_order() {
        let mut s = AppState::default();
        let prompt = |text: &str| ReviewCmd::SetPrompt {
            repo_id: "r".into(),
            prompt: Some(text.into()),
        };
        write_settings(&mut s, "r", prompt("A"));
        write_settings(&mut s, "r", prompt("B"));
        let sent = |s: &AppState| {
            s.outbox
                .iter()
                .filter_map(|c| match c {
                    Command::Review(ReviewCmd::SetPrompt { prompt, .. }) => prompt.clone(),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(sent(&s), ["A"]);
        let answer = |write| ReviewUpdate::Settings {
            repo_id: "r".into(),
            write,
            generation: 2,
            result: Err("no database".into()),
        };
        // A plain load's answer frees nothing.
        apply_review(&mut s, answer(false));
        assert_eq!(sent(&s), ["A"]);
        apply_review(&mut s, answer(true));
        assert_eq!(sent(&s), ["A", "B"]);
        apply_review(&mut s, answer(true));
        assert!(s.reviews.settings_writes.is_empty());
    }

    fn prompt_write(text: &str) -> ReviewCmd {
        ReviewCmd::SetPrompt {
            repo_id: "r".into(),
            prompt: Some(text.into()),
        }
    }

    fn answered(write: bool, generation: u64, result: Result<(), &str>) -> ReviewUpdate {
        ReviewUpdate::Settings {
            repo_id: "r".into(),
            write,
            generation,
            result: result
                .map(|()| Box::new(empty_info()))
                .map_err(str::to_owned),
        }
    }

    fn empty_info() -> ReviewSettingsInfo {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = claudette::db::Database::open(&dir.path().join("db")).expect("database");
        db.insert_repository(&crate::state::tests_support::repository("r"))
            .expect("repository");
        ReviewSettingsInfo {
            settings: claudette::pr_review::settings::review_settings(&db, "r").expect("settings"),
            model_issue: None,
        }
    }

    fn start(number: u64) -> ReviewCmd {
        ReviewCmd::Start(Box::new(ReviewRequest {
            repo_id: "r".into(),
            number,
            ..Default::default()
        }))
    }

    fn kinds(s: &AppState) -> Vec<&'static str> {
        s.outbox
            .iter()
            .filter_map(|c| match c {
                Command::Review(ReviewCmd::Start(_)) => Some("start"),
                Command::Review(ReviewCmd::SetPrompt { .. }) => Some("write"),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_start_waits_for_the_writes_before_it() {
        let mut s = AppState::default();
        write_settings(&mut s, "r", prompt_write("A"));
        write_settings(&mut s, "r", prompt_write("B"));
        send_after_writes(&mut s, "r", start(7));
        assert_eq!(kinds(&s), ["write"]);
        apply_review(&mut s, answered(true, 0, Ok(())));
        assert_eq!(kinds(&s), ["write", "write"]);
        apply_review(&mut s, answered(true, 0, Ok(())));
        assert_eq!(kinds(&s), ["write", "write", "start"]);
        assert!(s.reviews.settings_writes.is_empty());
        // Nothing on its way: at once.
        send_after_writes(&mut s, "r", start(8));
        assert_eq!(kinds(&s).len(), 4);
    }

    #[test]
    fn a_failed_save_stops_the_start_behind_it_and_says_why() {
        let mut s = AppState::default();
        s.reviews.starting.insert(("r".into(), 7));
        write_settings(&mut s, "r", prompt_write("A"));
        send_after_writes(&mut s, "r", start(7));
        apply_review(&mut s, answered(true, 0, Err("disk full")));
        assert_eq!(kinds(&s), ["write"]);
        let key = ("r".to_owned(), 7);
        assert!(!s.reviews.starting.contains(&key));
        assert!(s.reviews.failed_at.contains_key(&key));
        let why = s.reviews.started[&key].as_ref().expect_err("failed");
        assert!(why.contains("disk full"), "{why}");
    }

    #[test]
    fn a_load_overtaken_by_a_write_is_dropped() {
        // Asked before the write went out.
        let mut s = AppState::default();
        load_settings(&mut s, "r");
        write_settings(&mut s, "r", prompt_write("A"));
        apply_review(&mut s, answered(false, 0, Ok(())));
        assert!(s.reviews.settings.is_empty());
        // Asked while it was on its way, answered after it landed.
        load_settings(&mut s, "r");
        apply_review(&mut s, answered(true, 0, Ok(())));
        apply_review(&mut s, answered(false, 1, Err("old")));
        assert!(matches!(s.reviews.settings.get("r"), Some(Ok(_))));
        assert!(s.reviews.settings_error.is_empty());
    }

    #[test]
    fn only_the_latest_ask_for_new_commits_is_used() {
        let mut s = AppState::default();
        ask_changes(&mut s, "r", Vec::new());
        ask_changes(&mut s, "r", Vec::new());
        let reply = |generation, head: &str| ReviewUpdate::Changes {
            repo_id: "r".into(),
            generation,
            result: Ok(vec![ReviewChange {
                number: 7,
                workspace_id: "w".into(),
                reviewed_sha: "a".into(),
                head_sha: head.into(),
                commits: claudette::ops::review_changes::NewCommits::Unknown,
            }]),
        };
        let shown = |s: &AppState| format!("{:?}", s.reviews.changes.get("r"));
        apply_review(&mut s, reply(2, "newer"));
        let latest = shown(&s);
        apply_review(&mut s, reply(1, "older"));
        assert_eq!(shown(&s), latest);
    }

    #[test]
    fn a_start_records_when_it_failed_and_that_setup_was_skipped() {
        use crate::backend::review::ReviewStarted;
        let mut s = AppState::default();
        let started = |result| ReviewUpdate::Started {
            repo_id: "r".into(),
            number: 7,
            result,
        };
        apply_review(&mut s, started(Err("no fetch".into())));
        assert!(s.reviews.failed_at.contains_key(&("r".into(), 7)));

        let link = serde_json::from_value(serde_json::json!({
            "workspace_id": "w", "repo_id": "r", "kind": "pr", "number": 7,
            "url": "", "title": "", "purpose": "review", "reviewed_sha": null,
            "reviewed_at": null, "review_head_sha": null, "created_at": "",
            "review_run": null,
        }))
        .expect("link");
        let result = ReviewStarted {
            outcome: ReviewOutcome::Created,
            workspace: workspace("w"),
            default_session_id: "c".into(),
            is_fork: Some(false),
            head_sha: Some("abc".into()),
            link,
            setup_result: None,
            setup_skipped: true,
            prompt_source: None,
            model: None,
            backend_id: None,
        };
        apply_review(&mut s, started(Ok(Box::new(result))));
        // The next start says nothing about setup; the note stays.
        apply_review(&mut s, started(Err("again".into())));
        assert!(s.reviews.setup_skipped.contains("w"));
    }

    #[test]
    fn only_the_answered_request_leaves_the_screen() {
        let mut s = AppState::default();
        let request = AllowRequest {
            request_id: "r1".into(),
            workspace_id: "w".into(),
            workspace_name: "review-7".into(),
            head_sha: "abc".into(),
        };
        apply_trust(&mut s, TrustUpdate::Requested(request));
        for (id, open) in [("other", true), ("r1", false)] {
            apply_trust(
                &mut s,
                TrustUpdate::RequestClosed {
                    request_id: id.into(),
                },
            );
            assert_eq!(s.reviews.request.is_some(), open);
        }
    }
}
