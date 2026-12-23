//! What a bot is told about the change.

use super::*;
use crate::bots::BotSource;
use crate::permissions::{is_bypass_tools, is_review_read_command, tools_for_level};

fn told(permission: BotPermission, diff: Option<String>) -> String {
    let bot = Bot {
        permission,
        ..text_bot("b", AnswerFormat::Text)
    };
    let copy = BotCopy {
        agent: bot.agent.clone(),
        bot,
        source: BotSource::App,
        instructions: "Look.".into(),
    };
    let request = bot::Request {
        diff,
        ..Default::default()
    };
    bot::first_prompt(&copy, &request)
}

#[test]
fn a_bot_is_sent_to_git_only_when_its_access_has_it() {
    let long = "+a line\n".repeat(10_000);
    for (permission, reads_git) in [
        (BotPermission::Readonly, false),
        (BotPermission::Review, true),
        (BotPermission::Standard, false),
        (BotPermission::Full, true),
    ] {
        for (diff, instead) in [
            (Some(long.clone()), "you saw only part of the change"),
            (None, "you did not see the change itself"),
        ] {
            let prompt = told(permission, diff);
            let case = format!("{permission:?}: {}", &prompt[prompt.len() - 400..]);
            assert_eq!(prompt.contains("with git."), reads_git, "{case}");
            for part in [instead, "does not let you run git", "You can open the"] {
                assert_eq!(prompt.contains(part), !reads_git, "{part:?} in {case}");
            }
        }
        // Nothing is missing, so nothing is said about it.
        let whole = told(permission, Some("+a line\n".into()));
        assert!(!whole.contains("with git.") && !whole.contains("run git"));
    }
}

/// `reads_git` says what the levels really allow.
#[test]
fn the_access_that_has_git_is_the_one_whose_level_allows_it() {
    for permission in BotPermission::ALL {
        let tools = tools_for_level(permission.as_level());
        let any_command = is_bypass_tools(&tools);
        // The review level's shell goes through this check.
        let checked = tools.iter().any(|t| t.starts_with("Bash("))
            && is_review_read_command("git diff main...HEAD");
        assert_eq!(
            permission.reads_git(),
            any_command || checked,
            "{permission:?}"
        );
    }
}
