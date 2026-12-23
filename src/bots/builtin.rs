//! The bots the app ships. All of them are read-only and use the app's
//! default agent, so they work on any install.

use super::model::{AnswerFormat, Bot, BotPicture};
use crate::model::PromptSource;

fn icon(name: &str) -> Option<BotPicture> {
    Some(BotPicture::Icon(name.into()))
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
    ]
}
