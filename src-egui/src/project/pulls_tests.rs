use claudette::scm::types::{IssueLabel, PullRequestReview, RequestedReviewer};

use super::*;

/// A row as the release before labels and review status cached it, after the
/// backend has filled in its empty defaults.
fn old_row() -> PullRequest {
    PullRequest {
        number: 42,
        title: "Fix".into(),
        url: "https://github.com/o/r/pull/42".into(),
        author: "octocat".into(),
        branch: "fix".into(),
        base: "main".into(),
        ci_status: Some(CiOverallStatus::Pending),
        latest_reviews: Some(Vec::new()),
        ..Default::default()
    }
}

fn pr() -> PullRequest {
    PullRequest {
        updated_at: Some("2026-12-01T00:00:00Z".into()),
        ..old_row()
    }
}

fn review(login: &str, state: ReviewState) -> PullRequestReview {
    PullRequestReview {
        login: login.into(),
        state,
        submitted_at: Some("2026-12-01T00:00:00Z".into()),
    }
}

fn user(login: &str) -> RequestedReviewer {
    RequestedReviewer {
        login: login.into(),
        name: None,
        kind: ReviewerKind::User,
    }
}

fn fixtures() -> Vec<PullRequest> {
    vec![
        PullRequest {
            number: 12,
            title: "Retry uploads".into(),
            branch: "fix/upload".into(),
            author: "Mira".into(),
            labels: vec![IssueLabel {
                name: "bug".into(),
                color: "ff0000".into(),
            }],
            requested_reviewers: vec![user("jonas")],
            ..pr()
        },
        PullRequest {
            number: 7,
            title: "Docs".into(),
            branch: "docs/x".into(),
            author: "tess".into(),
            assignees: vec!["jonas".into()],
            ..pr()
        },
    ]
}

fn numbers(search: &str, label: &str, person: &str) -> Vec<u64> {
    let query = Query {
        search: search.into(),
        label: label.into(),
        person: person.into(),
    };
    fixtures()
        .iter()
        .filter(|p| matches(p, &query))
        .map(|p| p.number)
        .collect()
}

#[test]
fn searches_title_number_and_branch() {
    assert_eq!(numbers("retry", "", ""), [12]);
    assert_eq!(numbers("#7", "", ""), [7]);
    assert_eq!(numbers("12", "", ""), [12]);
    assert_eq!(numbers("docs/", "", ""), [7]);
}

#[test]
fn filters_by_label_and_by_a_person_in_any_role() {
    assert_eq!(numbers("", "bug", ""), [12]);
    assert_eq!(numbers("", "", "jonas"), [12, 7]);
    assert_eq!(numbers("", "bug", "mira"), [12]);
    assert!(numbers("", "bug", "tess").is_empty());
    assert!(is_same_login("Mira", Some("mira")));
    assert!(!is_same_login("", Some("")));
}

#[test]
fn offers_each_label_and_person_once_and_copes_with_old_rows() {
    let mut prs = fixtures();
    prs.push(old_row());
    assert_eq!(label_options(&prs), ["bug"]);
    let people: Vec<String> = person_options(&prs).into_iter().map(|p| p.value).collect();
    assert_eq!(people, ["jonas", "mira", "octocat", "tess"]);
}

#[test]
fn lists_each_person_once_with_a_re_request_over_an_earlier_verdict() {
    let p = PullRequest {
        author: "mira".into(),
        assignees: vec!["jonas".into(), "lucie".into(), "mira".into()],
        latest_reviews: Some(vec![
            review("jonas", ReviewState::ChangesRequested),
            review("Me", ReviewState::Approved),
        ]),
        requested_reviewers: vec![user("jonas")],
        ..pr()
    };
    let (author, others) = people(&p, Some("me"));
    let author = author.unwrap();
    assert_eq!((author.name.as_str(), author.is_you), ("mira", false));
    let got: Vec<_> = others
        .iter()
        .map(|p| (p.name.as_str(), p.state, p.is_you))
        .collect();
    assert_eq!(
        got,
        [
            ("jonas", PersonState::Requested, false),
            ("Me", PersonState::Approved, true),
            ("lucie", PersonState::Assigned, false),
        ]
    );
}

#[test]
fn review_summary_says_nothing_about_an_old_row() {
    assert_eq!(review_summary(&old_row(), Some("me"), false), None);
}

#[test]
fn review_summary_puts_a_draft_then_a_request_of_you_first() {
    let draft = PullRequest {
        draft: true,
        ..pr()
    };
    assert_eq!(
        review_summary(&draft, Some("me"), true),
        Some(ReviewSummary::Draft)
    );
    let asked = PullRequest {
        requested_reviewers: vec![user("ME")],
        latest_reviews: Some(vec![review("jonas", ReviewState::Approved)]),
        ..pr()
    };
    assert_eq!(
        review_summary(&asked, Some("me"), false),
        Some(ReviewSummary::YourReview { approvals: 1 })
    );
    // A request to one of your teams only shows in the provider's queue.
    assert_eq!(
        review_summary(&pr(), Some("me"), true),
        Some(ReviewSummary::YourReview { approvals: 0 })
    );
}

#[test]
fn review_summary_reports_who_asked_for_changes() {
    let p = PullRequest {
        review_decision: Some(ReviewDecision::ChangesRequested),
        latest_reviews: Some(vec![review("me", ReviewState::ChangesRequested)]),
        ..pr()
    };
    assert!(matches!(
        review_summary(&p, Some("me"), false),
        Some(ReviewSummary::ChangesRequested { by: Some(by), by_you: true, .. }) if by == "me"
    ));
}

#[test]
fn review_summary_covers_approved_waiting_required_and_nothing_yet() {
    let approved = PullRequest {
        latest_reviews: Some(vec![review("a", ReviewState::Approved)]),
        ..pr()
    };
    assert_eq!(
        review_summary(&approved, None, false),
        Some(ReviewSummary::Approved { approvals: 1 })
    );
    let team = PullRequest {
        requested_reviewers: vec![RequestedReviewer {
            login: "o/core".into(),
            name: Some("Core".into()),
            kind: ReviewerKind::Team,
        }],
        ..pr()
    };
    assert_eq!(
        review_summary(&team, None, false),
        Some(ReviewSummary::Waiting {
            from: vec![Reviewer {
                name: "Core".into(),
                is_you: false
            }]
        })
    );
    let required = PullRequest {
        review_decision: Some(ReviewDecision::ReviewRequired),
        ..pr()
    };
    assert_eq!(
        review_summary(&required, None, false),
        Some(ReviewSummary::ReviewRequired {
            approvals: 0,
            commenters: vec![]
        })
    );
    assert_eq!(
        review_summary(&pr(), None, false),
        Some(ReviewSummary::None)
    );
}

#[test]
fn claims_nothing_without_review_data() {
    // The GitLab list names reviewers, reviewed or not, and nothing about reviews.
    let gitlab = PullRequest {
        latest_reviews: None,
        requested_reviewers: vec![user("jonas")],
        ..pr()
    };
    assert_eq!(
        review_summary(&gitlab, Some("me"), false),
        Some(ReviewSummary::Reviewers {
            from: vec![Reviewer {
                name: "jonas".into(),
                is_you: false
            }]
        })
    );
    assert_eq!(
        review_summary(&gitlab, Some("jonas"), false),
        Some(ReviewSummary::YouReviewer)
    );
    assert_eq!(
        review_summary(&gitlab, Some("me"), true),
        Some(ReviewSummary::YouReviewer)
    );
    let nobody = PullRequest {
        requested_reviewers: vec![],
        ..gitlab.clone()
    };
    assert_eq!(review_summary(&nobody, Some("me"), false), None);
    assert_eq!(
        people(&gitlab, Some("me")).1[0].state,
        PersonState::Reviewer
    );

    // An empty list, as GitHub sends it, does claim them.
    let github = PullRequest {
        latest_reviews: Some(vec![]),
        ..gitlab
    };
    assert!(matches!(
        review_summary(&github, Some("me"), false),
        Some(ReviewSummary::Waiting { .. })
    ));
    assert_eq!(
        review_summary(&github, Some("jonas"), false),
        Some(ReviewSummary::YourReview { approvals: 0 })
    );
    assert_eq!(
        people(&github, Some("me")).1[0].state,
        PersonState::Requested
    );
}

#[test]
fn says_who_commented_when_nobody_gave_a_verdict() {
    let p = PullRequest {
        latest_reviews: Some(vec![review("ines", ReviewState::Commented)]),
        ..pr()
    };
    assert_eq!(
        review_summary(&p, Some("me"), false),
        Some(ReviewSummary::Commented {
            commenters: vec![Reviewer {
                name: "ines".into(),
                is_you: false
            }]
        })
    );
}

#[test]
fn only_http_and_https_are_web_urls() {
    assert!(is_web_url("https://example.com/1"));
    assert!(is_web_url("HTTP://example.com/1"));
    for bad in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "claudette://x",
        "",
    ] {
        assert!(!is_web_url(bad), "{bad}");
    }
}

#[test]
fn a_failing_count_shows_while_the_rollup_is_pending() {
    let failing = PullRequest {
        failing_checks: Some(2),
        ..pr()
    };
    assert_eq!(checks_summary(&failing), Some(Checks::Failing(Some(2))));
    let none = PullRequest {
        ci_status: None,
        failing_checks: Some(0),
        ..pr()
    };
    assert_eq!(checks_summary(&none), None);
    assert_eq!(checks_summary(&old_row()), Some(Checks::Pending));
}

#[test]
fn only_plain_hex_is_a_label_colour() {
    assert_eq!(label_color("a2eeef"), Some([0xa2, 0xee, 0xef]));
    assert_eq!(label_color("#FFF"), Some([255, 255, 255]));
    for bad in ["", "red", "ffff", "000000;background:url(x)", "var(--x)"] {
        assert_eq!(label_color(bad), None, "{bad}");
    }
}

#[test]
fn recognises_the_runtimes_sign_in_failure_and_nothing_looser() {
    assert!(is_sign_in_error(Some("CLI tool 'gh' is not authenticated")));
    assert!(!is_sign_in_error(Some("Operation timed out")));
    assert!(!is_sign_in_error(None));
}
