//! The bots the app ships. They use the app's default agent, so they work on
//! any install, and all but [`IMPLEMENTER`] are read-only.

use super::model::{AnswerFormat, Bot, BotPermission, BotPicture, handle_key};
use crate::model::PromptSource;

fn icon(name: &str) -> Option<BotPicture> {
    Some(BotPicture::Icon(name.into()))
}

/// The one built-in that edits files.
pub const IMPLEMENTER: &str = "implementer";

/// Whether a repository's bot with this handle is used instead of the
/// built-in. Repositories could define an `implementer` before the app had one,
/// and the owner's approval of it must not turn into the use of another bot.
/// The handles of the other built-ins were the app's from the start.
pub(super) fn yields_to_repository(handle: &str) -> bool {
    handle_key(handle) == IMPLEMENTER
}

pub fn builtin_bots() -> Vec<Bot> {
    vec![
        Bot {
            handle: "reviewer".into(),
            name: "Reviewer".into(),
            picture: icon("search-check"),
            purpose: "Reviews a change for bugs, regressions and missing tests.".into(),
            instructions: PromptSource {
                builtin: Some("reviewer".into()),
                ..PromptSource::default()
            },
            answer_format: AnswerFormat::Findings,
            ..Bot::default()
        },
        Bot {
            handle: "security-reviewer".into(),
            name: "Security reviewer".into(),
            picture: icon("shield"),
            purpose: "Reviews a change for security problems only.".into(),
            instructions: PromptSource {
                builtin: Some("reviewer".into()),
                append: Some(
                    "Review for security only: who can reach the changed code, input that is \
                     trusted without a check, injection, path traversal, exposed secrets, and \
                     checks that let a request through when they fail. Leave out style and \
                     general correctness unless it has a security consequence."
                        .into(),
                ),
                ..PromptSource::default()
            },
            answer_format: AnswerFormat::Findings,
            ..Bot::default()
        },
        Bot {
            handle: "docs-reviewer".into(),
            name: "Docs reviewer".into(),
            picture: icon("book-open"),
            purpose: "Reviews a change to documentation.".into(),
            instructions: PromptSource {
                builtin: Some("reviewer".into()),
                append: Some(
                    "Review the documentation only: statements the code contradicts, steps, \
                     commands and settings that do not work as written, links and names that \
                     lead nowhere, and changed behavior the documents still describe the old \
                     way. Check each claim against the code. Leave out matters of taste."
                        .into(),
                ),
                ..PromptSource::default()
            },
            answer_format: AnswerFormat::Findings,
            ..Bot::default()
        },
        Bot {
            handle: "planner".into(),
            name: "Planner".into(),
            picture: icon("list-checks"),
            purpose: "Plans a change without making it.".into(),
            instructions: PromptSource {
                inline: Some(
                    "Plan the change you are asked about. Do not edit anything. Read the code it \
                     touches and the code that calls it first. Then give the steps in order, \
                     naming the files each one changes, the behavior that must stay the same, \
                     how to test the result, and any question that has to be answered before \
                     work starts."
                        .into(),
                ),
                ..PromptSource::default()
            },
            answer_format: AnswerFormat::Plan,
            ..Bot::default()
        },
        Bot {
            handle: IMPLEMENTER.into(),
            name: "Implementer".into(),
            picture: icon("wrench"),
            purpose: "Makes a change and leaves it uncommitted for you to check.".into(),
            instructions: PromptSource {
                inline: Some(
                    "Make the change you are asked for, and nothing else. Read the repository's \
                     agent instructions, the code you will change and the code that calls it \
                     first. Keep behavior you were not asked to change, and update the tests and \
                     documentation the change affects. Never delete a test or weaken a check to \
                     make it pass. If the request contradicts the code, or you would have to \
                     guess at something important, stop and say so in your report.\n\n\
                     Leave every change uncommitted in the workspace. Do not commit, push, \
                     switch or create branches, or open a pull request, even if the \
                     repository's instructions say to: that happens after you are done.\n\n\
                     You may have no way to run commands. Then put each check you could not run \
                     under `unverified` in your report, and never under `checks`. Such a check \
                     does not stop the work from being `completed`; a check that ran and failed \
                     does."
                        .into(),
                ),
                ..PromptSource::default()
            },
            permission: BotPermission::Standard,
            answer_format: AnswerFormat::Worker,
            timeout_minutes: Some(60),
            ..Bot::default()
        },
    ]
}
