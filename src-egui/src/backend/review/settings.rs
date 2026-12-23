//! A repository's review prompt and model, over
//! [`claudette::pr_review::settings`].

use claudette::db::Database;
use claudette::ops::OpsError;
use claudette::pr_review::model::ReviewModelIssue;
use claudette::pr_review::settings::{self as core, ReviewSettings};

use super::ReviewUpdate;
use crate::backend::{Worker, with_db};

#[derive(Debug, Clone)]
pub struct ReviewSettingsInfo {
    pub settings: ReviewSettings,
    /// Set when a review can't run on the resolved model.
    pub model_issue: Option<ReviewModelIssue>,
}

/// Apply `change`, then read the settings as they are now.
async fn change_and_read(
    w: &Worker,
    repo_id: String,
    change: impl FnOnce(&Database, &str) -> Result<(), OpsError> + Send + 'static,
) -> Result<ReviewSettingsInfo, String> {
    with_db(w, move |db| {
        change(db, &repo_id).map_err(|e| e.to_string())?;
        let settings = core::review_settings(db, &repo_id).map_err(|e| e.to_string())?;
        let model_issue = super::check::review_model_issue(
            db,
            settings.model.backend_id.as_deref(),
            settings.model.model.as_deref(),
        );
        Ok(ReviewSettingsInfo {
            settings,
            model_issue,
        })
    })
    .await
}

/// The settings a review starts with.
pub(super) async fn load(w: &Worker, repo_id: String) -> Result<ReviewSettings, String> {
    let info = change_and_read(w, repo_id, |_, _| Ok(())).await?;
    Ok(info.settings)
}

pub(super) async fn answer(
    w: &Worker,
    repo_id: String,
    write: bool,
    generation: u64,
    change: impl FnOnce(&Database, &str) -> Result<(), OpsError> + Send + 'static,
) {
    let result = change_and_read(w, repo_id.clone(), change)
        .await
        .map(Box::new);
    super::emit(
        w,
        ReviewUpdate::Settings {
            repo_id,
            write,
            generation,
            result,
        },
    );
}
