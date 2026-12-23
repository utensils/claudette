//! The logic behind the pull request table.
//!
//! Every supplementary field on a [`PullRequest`] is optional: rows cached by an
//! earlier release, older remote servers and third-party SCM plugins omit
//! them, so nothing here may read absence as a fact about the PR.

use std::collections::{BTreeSet, HashMap};

use claudette::scm::types::{
    CiOverallStatus, PrState, PullRequest, ReviewDecision, ReviewState, ReviewerKind,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    Open,
    Review,
    Mine,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub search: String,
    /// Label name, or empty for any.
    pub label: String,
    /// Login or team slug, lowercased, or empty for anyone.
    pub person: String,
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.search.trim().is_empty() && self.label.is_empty() && self.person.is_empty()
    }
}

fn fold(s: &str) -> String {
    s.to_lowercase()
}

pub fn is_same_login(a: &str, b: Option<&str>) -> bool {
    b.is_some_and(|b| !b.is_empty() && fold(a) == fold(b))
}

/// Logins (and team slugs) involved in a PR in any role.
fn involves(pr: &PullRequest, person: &str) -> bool {
    std::iter::once(pr.author.as_str())
        .chain(pr.assignees.iter().map(String::as_str))
        .chain(pr.requested_reviewers.iter().map(|r| r.login.as_str()))
        .chain(pr.latest_reviews.iter().flatten().map(|r| r.login.as_str()))
        .any(|name| !name.is_empty() && fold(name) == person)
}

fn matches_search(pr: &PullRequest, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    // "#12" searches numbers only; bare digits may also be in a title or branch.
    if let Some(number) = needle.strip_prefix('#') {
        return pr.number.to_string().starts_with(number);
    }
    fold(&pr.title).contains(needle)
        || fold(&pr.branch).contains(needle)
        || pr.number.to_string().contains(needle)
}

pub fn matches(pr: &PullRequest, query: &Query) -> bool {
    matches_search(pr, &fold(query.search.trim()))
        && (query.label.is_empty() || pr.labels.iter().any(|l| l.name == query.label))
        && (query.person.is_empty() || involves(pr, &query.person))
}

pub fn label_options<'a>(prs: impl IntoIterator<Item = &'a PullRequest>) -> Vec<String> {
    let names: BTreeSet<(String, &str)> = prs
        .into_iter()
        .flat_map(|pr| pr.labels.iter())
        .map(|l| (fold(&l.name), l.name.as_str()))
        .collect();
    names
        .into_iter()
        .map(|(_, name)| name.to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonOption {
    /// Lowercased, the value [`Query::person`] holds.
    pub value: String,
    pub name: String,
}

pub fn person_options<'a>(prs: impl IntoIterator<Item = &'a PullRequest>) -> Vec<PersonOption> {
    let mut by_key: HashMap<String, String> = HashMap::new();
    let mut put = |login: &str, name: &str| {
        if !login.is_empty() {
            by_key
                .entry(fold(login))
                .or_insert_with(|| name.to_string());
        }
    };
    for pr in prs {
        put(&pr.author, &pr.author);
        pr.assignees.iter().for_each(|a| put(a, a));
        for r in pr.latest_reviews.iter().flatten() {
            put(&r.login, &r.login);
        }
        for r in &pr.requested_reviewers {
            put(
                &r.login,
                r.name
                    .as_deref()
                    .filter(|n| !n.is_empty())
                    .unwrap_or(&r.login),
            );
        }
    }
    let mut out: Vec<PersonOption> = by_key
        .into_iter()
        .map(|(value, name)| PersonOption { value, name })
        .collect();
    out.sort_by_cached_key(|p| (fold(&p.name), p.value.clone()));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonState {
    Author,
    Assigned,
    /// Listed as a reviewer by a provider that doesn't say who has reviewed.
    Reviewer,
    Requested,
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
    Reviewed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub key: String,
    pub name: String,
    pub state: PersonState,
    pub is_you: bool,
}

fn review_person_state(state: ReviewState) -> PersonState {
    match state {
        ReviewState::Approved => PersonState::Approved,
        ReviewState::ChangesRequested => PersonState::ChangesRequested,
        ReviewState::Commented => PersonState::Commented,
        ReviewState::Dismissed => PersonState::Dismissed,
        ReviewState::Unknown => PersonState::Reviewed,
    }
}

/// Whether the provider says who has reviewed. GitLab doesn't, and keeps a
/// reviewer listed after they do, so a listed reviewer is not a pending one.
fn reports_reviews(pr: &PullRequest) -> bool {
    pr.latest_reviews.is_some()
}

/// The PR's author and, separately, everyone else on it, one entry each.
/// Reviewers come before people who are only assigned. An outstanding request
/// wins over an earlier verdict: the person has been asked to look again.
pub fn people(pr: &PullRequest, current_user: Option<&str>) -> (Option<Person>, Vec<Person>) {
    let author_key = fold(&pr.author);
    let mut others: Vec<Person> = Vec::new();
    let mut put = |login: &str, name: &str, state: PersonState, team: bool| {
        if login.is_empty() || (!team && fold(login) == author_key) {
            return;
        }
        let key = if team {
            format!("team:{}", fold(login))
        } else {
            fold(login)
        };
        let person = Person {
            is_you: !team && is_same_login(login, current_user),
            name: name.to_string(),
            state,
            key,
        };
        match others.iter_mut().find(|p| p.key == person.key) {
            Some(found) => *found = person,
            None => others.push(person),
        }
    };
    for r in pr.latest_reviews.iter().flatten() {
        put(&r.login, &r.login, review_person_state(r.state), false);
    }
    let listed = if reports_reviews(pr) {
        PersonState::Requested
    } else {
        PersonState::Reviewer
    };
    for r in &pr.requested_reviewers {
        let name = r
            .name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or(&r.login);
        put(&r.login, name, listed, r.kind == ReviewerKind::Team);
    }
    for login in &pr.assignees {
        if !others.iter().any(|p| p.key == fold(login))
            && !login.is_empty()
            && fold(login) != author_key
        {
            others.push(Person {
                key: fold(login),
                name: login.clone(),
                state: PersonState::Assigned,
                is_you: is_same_login(login, current_user),
            });
        }
    }
    let author = (!pr.author.is_empty()).then(|| Person {
        key: author_key.clone(),
        name: pr.author.clone(),
        state: PersonState::Author,
        is_you: is_same_login(&pr.author, current_user),
    });
    (author, others)
}

/// Whether the row says anything about review at all. A row cached before
/// these fields existed comes back with empty lists and nulls, which must not
/// read as "nobody is assigned".
fn has_review_details(pr: &PullRequest) -> bool {
    pr.updated_at.as_deref().is_some_and(|v| !v.is_empty())
        || pr.head_sha.as_deref().is_some_and(|v| !v.is_empty())
        || pr.review_decision.is_some()
        || pr.latest_reviews.as_ref().is_some_and(|v| !v.is_empty())
        || !pr.requested_reviewers.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewer {
    pub name: String,
    pub is_you: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewSummary {
    Draft,
    YourReview {
        approvals: usize,
    },
    ChangesRequested {
        by: Option<String>,
        by_you: bool,
        at: Option<String>,
    },
    Approved {
        approvals: usize,
    },
    Waiting {
        from: Vec<Reviewer>,
    },
    ReviewRequired {
        approvals: usize,
        commenters: Vec<Reviewer>,
    },
    Commented {
        commenters: Vec<Reviewer>,
    },
    None,
    // The two below are all that can be said when reviews aren't reported.
    YouReviewer,
    Reviewers {
        from: Vec<Reviewer>,
    },
}

pub fn is_draft(pr: &PullRequest) -> bool {
    pr.draft || pr.state == PrState::Draft
}

/// `in_review_queue`: the provider's review-requested list holds this PR, which
/// also covers requests made to a team the user is in.
pub fn review_summary(
    pr: &PullRequest,
    current_user: Option<&str>,
    in_review_queue: bool,
) -> Option<ReviewSummary> {
    if is_draft(pr) {
        return Some(ReviewSummary::Draft);
    }
    let reported = reports_reviews(pr);
    let reviews = pr.latest_reviews.as_deref().unwrap_or_default();
    let approvals = reviews
        .iter()
        .filter(|r| r.state == ReviewState::Approved)
        .count();
    let listed = || -> Vec<Reviewer> {
        pr.requested_reviewers
            .iter()
            .map(|r| Reviewer {
                name: r
                    .name
                    .clone()
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| r.login.clone()),
                is_you: r.kind != ReviewerKind::Team && is_same_login(&r.login, current_user),
            })
            .collect()
    };
    let asked_of_you = in_review_queue || listed().iter().any(|r| r.is_you);
    if asked_of_you && reported {
        return Some(ReviewSummary::YourReview { approvals });
    }
    let decision = pr.review_decision;
    // The latest objection; of two at the same time, the first listed.
    let latest = reviews
        .iter()
        .filter(|r| r.state == ReviewState::ChangesRequested)
        .rev()
        .max_by(|a, b| a.submitted_at.cmp(&b.submitted_at));
    if decision == Some(ReviewDecision::ChangesRequested)
        || (decision.is_none() && latest.is_some())
    {
        return Some(ReviewSummary::ChangesRequested {
            by: latest.map(|r| r.login.clone()),
            by_you: latest.is_some_and(|r| is_same_login(&r.login, current_user)),
            at: latest.and_then(|r| r.submitted_at.clone()),
        });
    }
    let requested = !pr.requested_reviewers.is_empty();
    if !reported {
        if decision == Some(ReviewDecision::Approved) {
            return Some(ReviewSummary::Approved { approvals: 0 });
        }
        if asked_of_you {
            return Some(ReviewSummary::YouReviewer);
        }
        return requested.then(|| ReviewSummary::Reviewers { from: listed() });
    }
    if !has_review_details(pr) {
        return None;
    }
    if decision == Some(ReviewDecision::Approved)
        || (decision.is_none() && approvals > 0 && !requested)
    {
        return Some(ReviewSummary::Approved { approvals });
    }
    if requested {
        return Some(ReviewSummary::Waiting { from: listed() });
    }
    let commenters: Vec<Reviewer> = reviews
        .iter()
        .filter(|r| r.state == ReviewState::Commented)
        .map(|r| Reviewer {
            name: r.login.clone(),
            is_you: is_same_login(&r.login, current_user),
        })
        .collect();
    Some(if decision == Some(ReviewDecision::ReviewRequired) {
        ReviewSummary::ReviewRequired {
            approvals,
            commenters,
        }
    } else if commenters.is_empty() {
        ReviewSummary::None
    } else {
        ReviewSummary::Commented { commenters }
    })
}

/// A provider's URL is stranger-supplied: only web links are opened.
pub fn is_web_url(url: &str) -> bool {
    let starts = |p: &str| {
        url.get(..p.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(p))
    };
    starts("http://") || starts("https://")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    Failing(Option<u32>),
    Success,
    Pending,
}

pub fn checks_summary(pr: &PullRequest) -> Option<Checks> {
    // A failing count is reported even while other checks are still running.
    if let Some(n) = pr.failing_checks.filter(|n| *n > 0) {
        return Some(Checks::Failing(Some(n)));
    }
    match pr.ci_status.as_ref()? {
        CiOverallStatus::Failure => Some(Checks::Failing(None)),
        CiOverallStatus::Success => Some(Checks::Success),
        CiOverallStatus::Pending => Some(Checks::Pending),
    }
}

/// A provider's label colour, or `None`. It is stranger-supplied text, so only
/// a plain hex value passes.
pub fn label_color(color: &str) -> Option<[u8; 3]> {
    let hex = color.strip_prefix('#').unwrap_or(color);
    if !matches!(hex.len(), 3 | 6) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(if hex.len() == 6 {
        [(n >> 16) as u8, (n >> 8) as u8, n as u8]
    } else {
        [8, 4, 0].map(|shift| (((n >> shift) & 0xf) * 17) as u8)
    })
}

/// The provider's name and the command that signs its CLI in.
pub fn provider_cli(provider: Option<&str>) -> Option<(&'static str, &'static str)> {
    match provider? {
        "scm-github" => Some(("GitHub", "gh auth login")),
        "scm-gitlab" => Some(("GitLab", "glab auth login")),
        _ => None,
    }
}

/// The plugin runtime words every sign-in failure "… is not authenticated".
pub fn is_sign_in_error(error: Option<&str>) -> bool {
    error.is_some_and(|e| {
        let e = e.to_ascii_lowercase();
        e.contains("is not authenticated") || e.contains("auth login")
    })
}

#[cfg(test)]
#[path = "pulls_tests.rs"]
mod tests;
