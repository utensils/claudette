use claudette::model::{AgentStatus, CodeTrust};
use claudette::ops::review_runs::ReviewRun;
use claudette::scm::types::{PullRequestReview, ReviewState};

use super::*;

fn view(id: &str) -> ReviewLinkView {
    ReviewLinkView {
        link: WorkspaceScmLinkRow {
            workspace_id: id.into(),
            repo_id: "r1".into(),
            kind: "pr".into(),
            number: 7,
            url: "u".into(),
            title: "t".into(),
            created_at: "2026-12-18 09:00:00".into(),
            purpose: "review".into(),
            reviewed_sha: Some("a".into()),
            reviewed_at: Some("2026-12-18 10:00:00".into()),
            review_head_sha: Some("a".into()),
        },
        review_run: None,
    }
}

fn edited(id: &str, f: impl FnOnce(&mut ReviewLinkView)) -> ReviewLinkView {
    let mut v = view(id);
    f(&mut v);
    v
}

fn run(state: ReviewRunState) -> ReviewRun {
    ReviewRun {
        chat_session_id: "s".into(),
        state,
        head_sha: "a".into(),
        started_at: "2026-12-18T09:59:00.000Z".into(),
        ended_at: None,
    }
}

fn with_run(id: &str, state: ReviewRunState) -> ReviewLinkView {
    edited(id, |v| v.review_run = Some(run(state)))
}

fn workspace(id: &str) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: "r1".into(),
        name: id.into(),
        branch_name: id.into(),
        worktree_path: None,
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: CodeTrust::Trusted,
    }
}

fn on_branch(id: &str, branch: &str) -> Workspace {
    Workspace {
        branch_name: branch.into(),
        ..workspace(id)
    }
}

fn archived(id: &str) -> Workspace {
    Workspace {
        status: WorkspaceStatus::Archived,
        ..workspace(id)
    }
}

fn links(list: impl IntoIterator<Item = ReviewLinkView>) -> Links {
    list.into_iter()
        .map(|v| (v.link.workspace_id.clone(), v))
        .collect()
}

fn pr() -> PullRequest {
    PullRequest {
        number: 7,
        branch: "feature".into(),
        is_fork: Some(false),
        head_sha: Some("a".into()),
        ..Default::default()
    }
}

#[test]
fn a_run_is_reported_as_such_even_for_a_finished_commit() {
    use ReviewRunState::*;
    for state in [Running, Waiting, Stopped, Failed, Finished] {
        assert_eq!(review_progress(&with_run("w", state)), Some(state));
    }
}

#[test]
fn a_review_the_app_was_closed_on_is_told_from_a_finished_one() {
    use ReviewRunState::{Failed, Finished};
    assert_eq!(review_progress(&view("w")), Some(Finished));
    let never = edited("w", |v| v.link.reviewed_sha = None);
    assert_eq!(review_progress(&never), Some(Failed));
    let moved = edited("w", |v| v.link.review_head_sha = Some("b".into()));
    assert_eq!(review_progress(&moved), Some(Failed));
    // An older finished run is not the one that was started since.
    let mut old_run = with_run("w", Finished);
    old_run.link.review_head_sha = Some("b".into());
    assert_eq!(review_progress(&old_run), Some(Failed));
    // No guessing for a backend that doesn't say.
    let silent = edited("w", |v| v.link.review_head_sha = None);
    assert_eq!(review_progress(&silent), None);
}

#[test]
fn the_backends_time_is_read_as_utc() {
    let at = chrono::DateTime::parse_from_rfc3339("2026-12-18T10:00:00Z").unwrap();
    assert_eq!(reviewed_at_ms(&view("w").link), Some(at.timestamp_millis()));
    for bad in [None, Some("nonsense".to_string())] {
        let v = edited("w", |v| v.link.reviewed_at = bad);
        assert_eq!(reviewed_at_ms(&v.link), None);
    }
}

#[test]
fn active_review_skips_work_issue_and_other_links() {
    let all = links([
        view("old"),
        edited("work", |v| v.link.purpose = "work".into()),
        edited("issue", |v| v.link.kind = "issue".into()),
        edited("other-pr", |v| v.link.number = 8),
        edited("other-repo", |v| v.link.repo_id = "r2".into()),
        view("now"),
    ]);
    let list: Vec<Workspace> = all
        .keys()
        .map(|id| {
            if id == "old" {
                archived(id)
            } else {
                workspace(id)
            }
        })
        .collect();
    let refs: Vec<&Workspace> = list.iter().collect();
    assert_eq!(active_review(&all, &refs, "r1", 7).unwrap().0.id, "now");
    assert!(active_review(&all, &refs, "r1", 9).is_none());
}

#[test]
fn the_latest_finished_review_wins_not_the_newest_workspace() {
    let all = links([
        edited("a", |v| v.link.created_at = "2026-12-19 00:00:00".into()),
        edited("b", |v| {
            v.link.reviewed_at = Some("2026-12-20 10:00:00".into())
        }),
        edited("unfinished", |v| {
            v.link.created_at = "2026-12-21 00:00:00".into();
            v.link.reviewed_sha = None;
            v.link.reviewed_at = None;
        }),
    ]);
    let (a, b, c) = (archived("a"), archived("b"), archived("unfinished"));
    let found = last_archived_review(&all, &[&a, &b, &c], "r1", 7).unwrap();
    assert_eq!(found.link.workspace_id, "b");

    // A tie falls back to the newer workspace.
    let tie = links([
        view("z"),
        edited("a", |v| v.link.created_at = "2026-12-18 09:30:00".into()),
    ]);
    let z = archived("z");
    let found = last_archived_review(&tie, &[&a, &z], "r1", 7).unwrap();
    assert_eq!(found.link.workspace_id, "a");

    // Active and deleted workspaces are ignored.
    let gone = links([view("active"), view("deleted")]);
    let active = workspace("active");
    assert!(last_archived_review(&gone, &[&active], "r1", 7).is_none());
}

#[test]
fn a_branch_match_needs_the_same_repository_and_no_review() {
    let mine = on_branch("w", "main");
    let pr = PullRequest {
        branch: "main".into(),
        ..pr()
    };
    let none = Links::new();
    let found = |pr: &PullRequest, links: &Links, repo| {
        workspace_on_pr_branch(pr, &[&mine], links, repo).is_some()
    };
    assert!(found(&pr, &none, "r1"));
    assert!(!found(&pr, &none, "r2"));
    let other = PullRequest {
        branch: "dev".into(),
        ..pr.clone()
    };
    assert!(!found(&other, &none, "r1"));
    // The agent or the user can check the branch out in the review worktree.
    assert!(!found(&pr, &links([view("w")]), "r1"));
    let work = links([edited("w", |v| v.link.purpose = "work".into())]);
    assert!(found(&pr, &work, "r1"));
    for is_fork in [Some(true), None] {
        let fork = PullRequest {
            is_fork,
            ..pr.clone()
        };
        assert!(!found(&fork, &none, "r1"));
    }
}

fn kind(r: &Relation) -> &'static str {
    match r {
        Relation::NeedsYou { .. } => "needs_you",
        Relation::Reviewing { .. } => "reviewing",
        Relation::OwnWorkspace { .. } => "own_workspace",
        Relation::Unfinished { .. } => "unfinished",
        Relation::ReviewUnknown { .. } => "review_unknown",
        Relation::NewCommits { .. } => "new_commits",
        Relation::Reviewed { .. } => "reviewed",
        Relation::ReviewedBefore { .. } => "reviewed_before",
        Relation::NotReviewed => "not_reviewed",
    }
}

/// A finished review of the current head, unless told otherwise.
struct Case {
    pr: PullRequest,
    workspaces: Vec<Workspace>,
    links: Links,
    asks: bool,
    changes: Vec<ReviewChange>,
    user: Option<&'static str>,
}

impl Default for Case {
    fn default() -> Self {
        Case {
            pr: pr(),
            workspaces: vec![on_branch("review", "review-7")],
            links: links([view("review")]),
            asks: false,
            changes: Vec::new(),
            user: None,
        }
    }
}

impl Case {
    fn check<R>(&self, f: impl FnOnce(Relation) -> R) -> R {
        let workspaces: Vec<&Workspace> = self.workspaces.iter().collect();
        let asks = self.asks;
        f(relation(&Input {
            pr: &self.pr,
            repo: "r1",
            workspaces: &workspaces,
            links: &self.links,
            needs_attention: &|_| asks,
            changes: &self.changes,
            current_user: self.user,
        }))
    }

    fn kind(&self) -> &'static str {
        self.check(|r| kind(&r))
    }
}

fn own_and_review() -> Vec<Workspace> {
    vec![on_branch("own", "feature"), on_branch("review", "review-7")]
}

#[test]
fn a_question_comes_first_whatever_else_is_true() {
    use ReviewRunState::*;
    for state in [Running, Finished, Failed] {
        let case = Case {
            asks: true,
            workspaces: own_and_review(),
            links: links([with_run("review", state)]),
            ..Default::default()
        };
        assert_eq!(case.kind(), "needs_you");
    }
}

#[test]
fn a_review_under_way_comes_before_your_own_workspace() {
    use ReviewRunState::*;
    let at = |state| Case {
        workspaces: own_and_review(),
        links: links([with_run("review", state)]),
        ..Default::default()
    };
    assert_eq!(at(Running).kind(), "reviewing");
    assert_eq!(at(Waiting).kind(), "needs_you");
    for state in [Finished, Stopped, Failed] {
        assert_eq!(at(state).kind(), "own_workspace");
    }
}

#[test]
fn your_own_workspace_is_found_by_its_link_too_for_a_fork_as_well() {
    let case = Case {
        pr: PullRequest {
            is_fork: Some(true),
            ..pr()
        },
        workspaces: vec![workspace("old"), workspace("new")],
        links: links([
            edited("old", |v| {
                v.link.purpose = "work".into();
                v.link.created_at = "2026-12-01 00:00:00".into();
            }),
            edited("new", |v| v.link.purpose = "work".into()),
        ]),
        ..Default::default()
    };
    case.check(|r| {
        assert!(matches!(r, Relation::OwnWorkspace { workspace } if workspace.id == "new"));
    });
}

#[test]
fn a_cut_short_re_review_is_said_to_be() {
    for state in [ReviewRunState::Stopped, ReviewRunState::Failed] {
        let mut v = with_run("review", state);
        v.link.review_head_sha = Some("b".into());
        let case = Case {
            links: links([v]),
            ..Default::default()
        };
        case.check(|r| {
            assert!(matches!(r, Relation::Unfinished { stopped, .. }
                if stopped == (state == ReviewRunState::Stopped)));
        });
    }
}

#[test]
fn an_active_review_workspace_never_offers_a_first_review() {
    let unknown = Case {
        links: links([edited("review", |v| {
            v.link.review_head_sha = None;
            v.link.reviewed_sha = None;
        })]),
        ..Default::default()
    };
    assert_eq!(unknown.kind(), "review_unknown");
    let silent = Case {
        links: links([edited("review", |v| v.link.review_head_sha = None)]),
        ..Default::default()
    };
    assert_eq!(silent.kind(), "reviewed");
}

#[test]
fn nothing_is_new_only_when_the_head_is_known() {
    for (head, up) in [(Some("a"), true), (Some("A"), true), (None, false)] {
        let case = Case {
            pr: PullRequest {
                head_sha: head.map(Into::into),
                ..pr()
            },
            ..Default::default()
        };
        case.check(|r| {
            assert!(matches!(r, Relation::Reviewed { up_to_date, .. } if up_to_date == up));
        });
    }
}

#[test]
fn new_commits_are_counted_only_from_an_answer_about_these_two() {
    let change = |ws: &str, from: &str, to: &str, commits| ReviewChange {
        workspace_id: ws.into(),
        number: 7,
        reviewed_sha: from.into(),
        head_sha: to.into(),
        commits,
    };
    let count = |changes| {
        let case = Case {
            pr: PullRequest {
                head_sha: Some("b".into()),
                ..pr()
            },
            changes,
            ..Default::default()
        };
        case.check(|r| match r {
            Relation::NewCommits { count, .. } => count,
            other => panic!("{}", kind(&other)),
        })
    };
    let three = NewCommits::Counted { count: 3 };
    assert_eq!(
        count(vec![change("review", "a", "b", three.clone())]),
        Some(3)
    );
    for other in [
        vec![],
        vec![change("review", "a", "b", NewCommits::NotCountable)],
        vec![change("review", "a", "b", NewCommits::Unknown)],
        vec![change("review", "x", "b", three.clone())],
        vec![change("review", "a", "x", three.clone())],
        vec![change("x", "a", "b", three.clone())],
    ] {
        assert_eq!(count(other), None);
    }
}

fn own_verdict(login: &str, at: Option<&str>) -> PullRequest {
    PullRequest {
        latest_reviews: Some(vec![PullRequestReview {
            login: login.into(),
            state: ReviewState::Approved,
            submitted_at: at.map(Into::into),
        }]),
        ..pr()
    }
}

#[test]
fn an_archived_review_is_remembered_then_one_on_the_provider() {
    let reviewed = |workspaces| Case {
        pr: own_verdict("Me", Some("2026-12-19T08:00:00Z")),
        user: Some("me"),
        workspaces,
        ..Default::default()
    };
    reviewed(vec![archived("review")]).check(|r| {
        assert!(
            matches!(r, Relation::ReviewedBefore { link: Some(l), at_ms }
            if l.link.workspace_id == "review" && at_ms == reviewed_at_ms(&l.link))
        );
    });
    let ms = chrono::DateTime::parse_from_rfc3339("2026-12-19T08:00:00Z")
        .unwrap()
        .timestamp_millis();
    reviewed(vec![]).check(|r| {
        assert!(matches!(r, Relation::ReviewedBefore { link: None, at_ms } if at_ms == Some(ms)));
    });
}

#[test]
fn someone_elses_review_is_not_yours() {
    for user in [Some("me"), None] {
        let case = Case {
            pr: own_verdict("them", None),
            user,
            workspaces: vec![],
            links: Links::new(),
            ..Default::default()
        };
        assert_eq!(case.kind(), "not_reviewed");
    }
}
