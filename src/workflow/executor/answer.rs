//! What the owner says to a run's question, and may write along with it.

use serde_json::json;

use super::super::event::Event;
use super::super::store::{Applied, StoreError};
use super::{Done, Executor};

/// The longest comment that goes with an answer, in characters.
pub const MAX_COMMENT_CHARS: usize = 10_000;

/// Why an answer was not taken. The question is still open.
#[derive(Debug)]
pub enum AnswerError {
    CommentTooLong {
        chars: usize,
    },
    /// The workspace could not be woken.
    StillAsleep(String),
    Store(StoreError),
}

impl AnswerError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::CommentTooLong { .. } => "comment_too_long",
            Self::StillAsleep(_) => "workspace_unavailable",
            Self::Store(e) => e.code(),
        }
    }
}

impl std::fmt::Display for AnswerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CommentTooLong { chars } => write!(
                f,
                "the comment has {chars} characters, and the limit is {MAX_COMMENT_CHARS}"
            ),
            Self::StillAsleep(e) => write!(f, "the workspace could not be woken: {e}"),
            Self::Store(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for AnswerError {}

impl From<StoreError> for AnswerError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<rusqlite::Error> for AnswerError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

/// What counts of a comment, if it is not too long.
pub(super) fn checked(comment: Option<&str>) -> Result<Option<&str>, AnswerError> {
    let comment = comment.map(str::trim).filter(|c| !c.is_empty());
    let chars = comment.map_or(0, |c| c.chars().count());
    match chars > MAX_COMMENT_CHARS {
        true => Err(AnswerError::CommentTooLong { chars }),
        false => Ok(comment),
    }
}

impl Executor {
    /// The owner answers the question `action` of a run: `retry` runs the step
    /// again with every agent, and `stop` ends the run. An answer to a question
    /// that is no longer open changes nothing. Follow it with [`Self::drive`].
    ///
    /// Only the owner, in the app, like [`Self::start_bots`].
    pub fn answer_run_question(&self, run_id: &str, action: &str, answer: &str) -> Done<Applied> {
        self.answered(run_id, action, answer, None)
    }

    /// [`Self::answer_run_question`] with what the owner wrote. It is saved
    /// with the answer, and the next step's bots of a workflow are told.
    pub fn answer_run_question_with(
        &self,
        run_id: &str,
        action: &str,
        answer: &str,
        comment: Option<&str>,
    ) -> Result<Applied, AnswerError> {
        let comment = checked(comment)?;
        Ok(self.answered(run_id, action, answer, comment)?)
    }

    fn answered(
        &self,
        run_id: &str,
        action: &str,
        answer: &str,
        comment: Option<&str>,
    ) -> Done<Applied> {
        let event = Event::Answered {
            action: action.into(),
            answer: answer.into(),
        };
        let result = comment.map(|comment| json!({ "comment": comment }));
        self.apply(run_id, &event, result.as_ref())
    }
}
