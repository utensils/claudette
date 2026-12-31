//! What the owner writes with an answer.

use super::super::super::{AnswerError, MAX_COMMENT_CHARS};
use super::*;

async fn at_the_plan() -> (Fixture, String) {
    let f = Fixture::with_git();
    let run = f.start(&workflow("plan", steps()), &cast()).await;
    f.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
        .await;
    (f, run)
}

#[tokio::test]
async fn a_comment_is_kept_with_its_answer() {
    let (f, run) = at_the_plan().await;
    let question = f.shown(&run).question.unwrap().action_id;
    f.owner_says(&run, "revise", Some("  Use a menu, not a switch. "))
        .await;
    f.reports(&run, "planner", &json!({"plan": "1. Add a menu."}))
        .await;
    f.owner_says(&run, "approve", None).await;
    let answers = f.shown(&run).answers;
    let said: Vec<_> = answers
        .iter()
        .map(|a| (a.step.as_str(), a.answer.as_str(), a.comment.as_deref()))
        .collect();
    assert_eq!(
        said,
        [
            ("approve_plan", "revise", Some("Use a menu, not a switch.")),
            ("approve_plan", "approve", None),
        ]
    );
    assert_eq!(answers[0].action_id, question);
    // Older callers send none, and an empty one is none.
    assert!(f.sends().last().unwrap().1.contains("1. Add a menu."));
}

#[tokio::test]
async fn a_comment_that_is_too_long_leaves_the_question_open() {
    let (f, run) = at_the_plan().await;
    let question = f.shown(&run).question.unwrap().action_id;
    let answer = |chars: usize| {
        let comment = "é".repeat(chars);
        f.executor
            .answer_run_question_with(&run, &question, "revise", Some(&comment))
    };
    let refused = answer(MAX_COMMENT_CHARS + 1).unwrap_err();
    assert!(matches!(
        refused,
        AnswerError::CommentTooLong { chars: 10_001 }
    ));
    assert_eq!(f.status(&run), R::NeedsOwner);
    assert_eq!(f.shown(&run).answers, []);
    assert!(matches!(answer(MAX_COMMENT_CHARS), Ok(Applied::Changed(_))));
}

/// An answer that does not count is not shown as one.
#[tokio::test]
async fn an_ignored_answer_keeps_no_comment() {
    let (f, run) = at_the_plan().await;
    let question = f.shown(&run).question.unwrap().action_id;
    for (action, answer) in [
        (question.as_str(), "maybe"),
        ("1/plan/planner/1", "approve"),
    ] {
        let applied = f
            .executor
            .answer_run_question_with(&run, action, answer, Some("why"))
            .unwrap();
        assert!(matches!(applied, Applied::Ignored(_)));
    }
    assert_eq!(f.shown(&run).answers, []);
}
