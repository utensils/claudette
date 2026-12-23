//! Each repository's review prompt and model.
//!
//! The user's own setting wins, then the `review` block of `.claudette.json`,
//! then the default. Everything here takes a repository id and looks the
//! checkout up itself: the file is only ever read from the repository's main
//! checkout, never from a worktree, where a pull request could bring its own.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::prompt::DEFAULT_REVIEW_PROMPT;
use super::{REVIEW_PERMISSION_LEVEL, set_text};
use crate::config::load_config;
use crate::db::Database;
use crate::model::Repository;
use crate::ops::OpsError;

/// Which layer a value came from. `settings` and `repo` are the names setup
/// scripts already report (`ops::workspace::SetupResult::source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewSettingSource {
    /// The user's own setting for this repository.
    Settings,
    /// `.claudette.json` in the main checkout.
    Repo,
    /// The built-in prompt, or the app's default model.
    Default,
    /// Given for one review only; never a setting's own source.
    Request,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewPromptSetting {
    /// The template, variables not yet replaced.
    pub text: String,
    pub source: ReviewSettingSource,
}

/// `model` is `None` for the app's default model. `backend_id` is `None` when
/// the choice doesn't name one; it always comes from the same layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewModelSetting {
    pub model: Option<String>,
    pub backend_id: Option<String>,
    pub source: ReviewSettingSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewSettings {
    pub prompt: ReviewPromptSetting,
    pub model: ReviewModelSetting,
    /// Always [`REVIEW_PERMISSION_LEVEL`]; shown, never edited.
    pub permission_level: &'static str,
    /// The fixed rules every review session also gets; shown, never edited.
    pub session_rules: String,
    /// What each value falls back to when the user's own is reset.
    pub without_user: ReviewFallback,
    /// Why some or all of `.claudette.json` was not used.
    pub config_problems: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewFallback {
    pub prompt: ReviewPromptSetting,
    pub model: ReviewModelSetting,
}

impl ReviewSettings {
    /// The template of one review: the caller's own for this one, else the
    /// setting. Both may use variables.
    pub fn template(&self, this_time: Option<&str>) -> ReviewPromptSetting {
        match set_text(this_time) {
            Some(text) => ReviewPromptSetting {
                text,
                source: ReviewSettingSource::Request,
            },
            None => self.prompt.clone(),
        }
    }

    /// The backend and model of one review. A caller that names either has
    /// chosen both; the setting never fills in the other half.
    pub fn agent(
        &self,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let given = |v: Option<&str>| set_text(v).map(|v| v.trim().to_string());
        match (given(backend_id), given(model)) {
            (None, None) => (self.model.backend_id.clone(), self.model.model.clone()),
            chosen => chosen,
        }
    }
}

fn prompt_key(repo_id: &str) -> String {
    format!("repo:{repo_id}:review_prompt")
}

fn model_key(repo_id: &str) -> String {
    format!("repo:{repo_id}:review_model")
}

/// The backend of `review_model`, stored beside it as `ci_auto_fix_model` and
/// `ci_auto_fix_model_provider` are. Means nothing without a model.
fn model_provider_key(repo_id: &str) -> String {
    format!("repo:{repo_id}:review_model_provider")
}

fn repository(db: &Database, repo_id: &str) -> Result<Repository, OpsError> {
    db.get_repository(repo_id)?
        .ok_or_else(|| OpsError::NotFound("Repository not found".to_string()))
}

/// The settings a review of this repository starts with. A `.claudette.json`
/// that can't be read counts as absent and is named in `config_problems`.
pub fn review_settings(db: &Database, repo_id: &str) -> Result<ReviewSettings, OpsError> {
    let repo = repository(db, repo_id)?;
    let (file, config_problems) = match load_config(Path::new(&repo.path)) {
        Ok(config) => {
            let review = config.and_then(|c| c.review).unwrap_or_default();
            let problems = review.problems.clone();
            (review, problems)
        }
        Err(e) => (Default::default(), vec![e]),
    };

    let without_user = ReviewFallback {
        prompt: match file.prompt {
            Some(text) => ReviewPromptSetting {
                text,
                source: ReviewSettingSource::Repo,
            },
            None => ReviewPromptSetting {
                text: DEFAULT_REVIEW_PROMPT.to_string(),
                source: ReviewSettingSource::Default,
            },
        },
        model: ReviewModelSetting {
            source: match file.model {
                Some(_) => ReviewSettingSource::Repo,
                None => ReviewSettingSource::Default,
            },
            model: file.model,
            backend_id: file.backend_id,
        },
    };

    // Blank is "not set" here too: a paired client can write the keys itself.
    let stored = |key: String| -> Result<Option<String>, OpsError> {
        Ok(set_text(db.get_app_setting(&key)?.as_deref()))
    };
    let trimmed = |text: String| text.trim().to_string();
    let prompt = match stored(prompt_key(repo_id))? {
        Some(text) => ReviewPromptSetting {
            text,
            source: ReviewSettingSource::Settings,
        },
        None => without_user.prompt.clone(),
    };
    let model = match stored(model_key(repo_id))? {
        Some(model) => ReviewModelSetting {
            model: Some(trimmed(model)),
            backend_id: stored(model_provider_key(repo_id))?.map(trimmed),
            source: ReviewSettingSource::Settings,
        },
        None => without_user.model.clone(),
    };
    Ok(ReviewSettings {
        prompt,
        model,
        permission_level: REVIEW_PERMISSION_LEVEL,
        session_rules: super::rules::example_rules(),
        without_user,
        config_problems,
    })
}

fn store(db: &Database, key: &str, value: Option<String>) -> Result<(), OpsError> {
    match value {
        Some(value) => db.set_app_setting(key, &value)?,
        None => db.delete_app_setting(key)?,
    }
    Ok(())
}

/// Set the user's own prompt; `None` or blank resets it.
pub fn set_review_prompt(
    db: &Database,
    repo_id: &str,
    prompt: Option<&str>,
) -> Result<(), OpsError> {
    repository(db, repo_id)?;
    store(db, &prompt_key(repo_id), set_text(prompt))
}

/// Set the user's own model and the backend it runs on; a `None` or blank
/// `model` resets both.
pub fn set_review_model(
    db: &Database,
    repo_id: &str,
    model: Option<&str>,
    backend_id: Option<&str>,
) -> Result<(), OpsError> {
    repository(db, repo_id)?;
    let model = set_text(model).map(|m| m.trim().to_string());
    let backend_id = set_text(backend_id)
        .filter(|_| model.is_some())
        .map(|b| b.trim().to_string());
    // The old backend goes first, so an interrupted write never pairs it with
    // the new model.
    db.delete_app_setting(&model_provider_key(repo_id))?;
    store(db, &model_key(repo_id), model)?;
    store(db, &model_provider_key(repo_id), backend_id)
}

/// Forget everything the user set, leaving `.claudette.json` and the defaults.
pub fn reset_review_settings(db: &Database, repo_id: &str) -> Result<(), OpsError> {
    set_review_prompt(db, repo_id, None)?;
    set_review_model(db, repo_id, None, None)
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
