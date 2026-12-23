//! Pull request reviews from the project page: starting one in its own
//! read-only workspace, what its last run came to, and each repository's
//! review prompt and model. The rules are core's (`claudette::ops::review_*`
//! and `claudette::pr_review`).

mod check;
pub(crate) mod posts;
mod settings;
mod start;
mod state;
pub(crate) mod turn;

use claudette::ops::review_changes::{ListedPr, ReviewChange};
use claudette::ops::review_runs::ReviewLinkView;

pub use settings::ReviewSettingsInfo;
pub(crate) use start::create_for_ipc;
pub use start::{ReviewRequest, ReviewStarted};
pub(crate) use state::links;

use super::{Event, Worker};

#[derive(Debug, Clone)]
pub enum ReviewCmd {
    /// Start a review, in a new workspace or the pull request's own one.
    /// Answered with [`ReviewUpdate::Started`].
    Start(Box<ReviewRequest>),
    /// Which reviewed pull requests gained commits since. May fetch, so ask
    /// after the list is shown. Answered with [`ReviewUpdate::Changes`].
    Changes {
        repo_id: String,
        pull_requests: Vec<ListedPr>,
        /// Which ask this is, so that only the latest one's answer is used.
        generation: u64,
    },
    // Each of these is answered with [`ReviewUpdate::Settings`].
    LoadSettings {
        repo_id: String,
        /// Echoed back: a load overtaken by a write is dropped.
        generation: u64,
    },
    /// `None` or blank: back to the repository's prompt or the default.
    SetPrompt {
        repo_id: String,
        prompt: Option<String>,
    },
    /// `None` or blank `model`: forget the model and its backend.
    SetModel {
        repo_id: String,
        model: Option<String>,
        backend_id: Option<String>,
    },
}

impl ReviewCmd {
    pub(super) fn repo_id(&self) -> &str {
        match self {
            Self::Start(request) => &request.repo_id,
            Self::Changes { repo_id, .. }
            | Self::LoadSettings { repo_id, .. }
            | Self::SetPrompt { repo_id, .. }
            | Self::SetModel { repo_id, .. } => repo_id,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ReviewUpdate {
    /// The end of [`ReviewCmd::Start`], with the ids it was asked with. The
    /// new workspace's row, its link and its settings have arrived before.
    Started {
        repo_id: String,
        number: u64,
        result: Result<Box<ReviewStarted>, String>,
    },
    /// A review started or ended in this workspace, however it ended.
    Link(Box<ReviewLinkView>),
    Changes {
        repo_id: String,
        generation: u64,
        result: Result<Vec<ReviewChange>, String>,
    },
    Settings {
        repo_id: String,
        /// It answers a write rather than a load.
        write: bool,
        /// The load's own; zero for a write.
        generation: u64,
        result: Result<Box<ReviewSettingsInfo>, String>,
    },
}

fn emit(w: &Worker, update: ReviewUpdate) {
    w.emitter.emit(Event::Review(Box::new(update)));
}

pub async fn dispatch(w: &Worker, cmd: ReviewCmd) {
    match cmd {
        ReviewCmd::Start(request) => {
            let (repo_id, number) = (request.repo_id.clone(), request.number);
            let result = start::create(w, *request).await.map(Box::new);
            emit(
                w,
                ReviewUpdate::Started {
                    repo_id,
                    number,
                    result,
                },
            );
        }
        ReviewCmd::Changes {
            repo_id,
            pull_requests,
            generation,
        } => {
            let result = state::changes(w, &repo_id, pull_requests).await;
            let update = ReviewUpdate::Changes {
                repo_id,
                generation,
                result,
            };
            emit(w, update);
        }
        ReviewCmd::LoadSettings {
            repo_id,
            generation,
        } => {
            settings::answer(w, repo_id, false, generation, |_, _| Ok(())).await;
        }
        ReviewCmd::SetPrompt { repo_id, prompt } => {
            settings::answer(w, repo_id, true, 0, move |db, id| {
                claudette::pr_review::settings::set_review_prompt(db, id, prompt.as_deref())
            })
            .await;
        }
        ReviewCmd::SetModel {
            repo_id,
            model,
            backend_id,
        } => {
            settings::answer(w, repo_id, true, 0, move |db, id| {
                claudette::pr_review::settings::set_review_model(
                    db,
                    id,
                    model.as_deref(),
                    backend_id.as_deref(),
                )
            })
            .await;
        }
    }
}
