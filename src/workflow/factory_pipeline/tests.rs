use super::*;

fn every_pipeline() -> Vec<Pipeline> {
    let mut loops = vec![None];
    for auto_rounds in 0..=12 {
        for then_continue in [false, true] {
            loops.push(Some(Loop {
                auto_rounds,
                then_continue,
            }));
        }
    }
    let mut all = Vec::new();
    for review_loop in loops {
        for (review_fixes, lead_merges) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            all.push(Pipeline {
                review_loop,
                review_fixes,
                lead_merges,
            });
        }
    }
    all
}

#[test]
fn every_pipeline_is_a_valid_definition() {
    for pipeline in every_pipeline() {
        assert_eq!(pipeline.workflow().err(), None, "{pipeline:?}");
    }
}

/// Merging keeps the approval that scm steps need unless told otherwise.
#[test]
fn a_merge_waits_for_the_approval() {
    let pipeline = Pipeline {
        review_loop: None,
        review_fixes: true,
        lead_merges: true,
    };
    let workflow = pipeline.workflow().unwrap();
    assert!(workflow.definition().steps[MERGE].needs_approval());
}

fn worked(commit: &str) -> Happened {
    Happened::Worked {
        outcome: Some(outcome::COMPLETED),
        commit: commit.into(),
    }
}

fn reviewed(outcome: Option<&'static str>, head: &str, answer: Option<LoopAnswer>) -> Happened {
    Happened::Reviewed(Review {
        head: Head::At(head.into()),
        outcome,
        growth_stop: false,
        split: false,
        answer,
    })
}

/// Whatever is on record, in whatever order, the replay ends and sends the
/// engine only events it takes.
#[test]
fn any_history_can_be_replayed() {
    let some = [
        worked("a"),
        worked("b"),
        Happened::Worked {
            outcome: None,
            commit: "c".into(),
        },
        reviewed(Some(outcome::CLEAN), "a", None),
        reviewed(Some(outcome::BLOCKING), "b", Some(LoopAnswer::RunRound)),
        reviewed(Some(outcome::BLOCKING), "b", Some(LoopAnswer::TakeOver)),
        reviewed(None, "c", Some(LoopAnswer::Accept)),
        Happened::Reviewed(Review {
            head: Head::Unreadable,
            outcome: Some(outcome::CLEAN),
            growth_stop: true,
            split: true,
            answer: None,
        }),
        Happened::ChangesRequested,
        Happened::Approved,
    ];
    let distinct = |p: &Pipeline| {
        p.review_loop
            .is_none_or(|l| (1..=2).contains(&l.auto_rounds))
    };
    for pipeline in every_pipeline().iter().filter(|p| distinct(p)) {
        let workflow = pipeline.workflow().unwrap();
        for n in 0..some.len().pow(4) {
            let mut n = n;
            let history: Vec<Happened> = (0..4)
                .map(|_| {
                    let item = some[n % some.len()].clone();
                    n /= some.len();
                    item
                })
                .collect();
            let standing = replay(&workflow, &history);
            assert!(standing.is_ok(), "{pipeline:?} {history:?}");
        }
    }
}

/// The lead repairs an approved merge: the engine sees the commit move, and
/// wants it reviewed.
#[test]
fn work_nobody_asked_for_moves_the_commit() {
    let pipeline = Pipeline {
        review_loop: None,
        review_fixes: true,
        lead_merges: true,
    };
    let workflow = pipeline.workflow().unwrap();
    let mut history = vec![worked("a"), reviewed(Some(outcome::CLEAN), "a", None)];
    let at = |history: &[Happened]| replay(&workflow, history).unwrap().waits;
    assert_eq!(at(&history), Waits::ForApproval);
    history.push(worked("b"));
    assert_eq!(at(&history), Waits::ForReview);
    history.push(reviewed(Some(outcome::CLEAN), "b", None));
    assert_eq!(at(&history), Waits::ForApproval);
    history.push(Happened::Approved);
    assert_eq!(at(&history), Waits::ForSomeone);
}
