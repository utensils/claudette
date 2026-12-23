use std::collections::BTreeSet;

use super::*;
use crate::factory::review_rounds::is_open_blocking;
use crate::model::factory_review_loop::FindingOutcome;
use FindingPriority::{P0, P1, P2, P3};

fn finding(
    path: &str,
    line: Option<i64>,
    category: Option<&str>,
    priority: Option<FindingPriority>,
    scenario: &str,
) -> BlockingFinding {
    BlockingFinding {
        path: path.into(),
        line,
        scenario: scenario.into(),
        fix: format!("fix {scenario}"),
        priority,
        category: category.map(str::to_string),
        ..BlockingFinding::default()
    }
}

/// A finding at `src/a.rs:<line>`, category `correctness`.
fn at(line: i64, priority: Option<FindingPriority>, scenario: &str) -> BlockingFinding {
    finding(
        "src/a.rs",
        Some(line),
        Some("correctness"),
        priority,
        scenario,
    )
}

fn reviewer(name: &str, blocking: Vec<BlockingFinding>) -> ReviewerResult {
    let verdict = if blocking.is_empty() {
        ReviewVerdict::Approve
    } else {
        ReviewVerdict::ChangesRequested
    };
    ReviewerResult {
        reviewer: name.into(),
        report: Some(ReviewerReport {
            verdict,
            blocking,
            nits: vec![format!("{name} nit")],
            risks_checked: vec![],
            summary: format!("{name} summary"),
            dropped: vec![],
            acceptance_met: vec![],
        }),
    }
}

/// Asks for changes and lists nothing.
fn vague(name: &str) -> ReviewerResult {
    let mut r = reviewer(name, vec![]);
    r.report.as_mut().unwrap().verdict = ReviewVerdict::ChangesRequested;
    r
}

fn run(round: u32, previous: &[LedgerFinding], results: &[ReviewerResult]) -> CombinedReview {
    combine(
        results,
        &CombineOptions {
            round,
            blocking: None,
            previous,
        },
    )
}

fn first(results: &[ReviewerResult]) -> CombinedReview {
    run(1, &[], results)
}

fn with_blocking(blocking: &[FindingPriority], results: &[ReviewerResult]) -> CombinedReview {
    combine(
        results,
        &CombineOptions {
            round: 1,
            blocking: Some(blocking),
            previous: &[],
        },
    )
}

fn permutations<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.is_empty() {
        return vec![vec![]];
    }
    let mut out = Vec::new();
    for i in 0..items.len() {
        let mut rest = items.to_vec();
        let item = rest.remove(i);
        for mut p in permutations(&rest) {
            p.insert(0, item.clone());
            out.push(p);
        }
    }
    out
}

/// Four reports with joins, unplaced twins, a shared name and a failure.
fn mixed_panel() -> Vec<ReviewerResult> {
    vec![
        reviewer(
            "codex",
            vec![
                at(3, Some(P2), "codex says"),
                finding("src/b.rs", None, None, Some(P1), "same words"),
            ],
        ),
        reviewer(
            "claude",
            vec![
                finding("src/b.rs", None, None, Some(P1), "same words"),
                at(3, Some(P1), "claude says"),
                at(9, None, "no priority"),
            ],
        ),
        reviewer("codex", vec![at(3, Some(P0), "the other codex says")]),
        ReviewerResult {
            reviewer: "agy".into(),
            report: None,
        },
    ]
}

#[test]
fn every_finding_of_every_reviewer_is_kept_in_its_own_words() {
    let panel = mixed_panel();
    let combined = first(&panel);
    let mut kept: Vec<(String, String)> = combined
        .findings
        .iter()
        .flat_map(|f| &f.raised)
        .map(|r| (r.scenario.clone(), r.fix.clone()))
        .collect();
    let mut filed: Vec<(String, String)> = panel
        .iter()
        .filter_map(|r| r.report.as_ref())
        .flat_map(|r| &r.blocking)
        .map(|f| (f.scenario.clone(), f.fix.clone()))
        .collect();
    kept.sort();
    filed.sort();
    assert_eq!(kept, filed);
    let sources: BTreeSet<&str> = combined
        .findings
        .iter()
        .flat_map(|f| &f.raised)
        .map(|r| r.source.as_str())
        .collect();
    assert_eq!(sources.len(), filed.len(), "each source id is unique");
    // What is not a finding is kept too, and a silent reviewer is named.
    let nits: Vec<usize> = combined.reviewers.iter().map(|r| r.nits.len()).collect();
    let names: Vec<&str> = combined
        .reviewers
        .iter()
        .map(|r| r.reviewer.as_str())
        .collect();
    assert_eq!(names, ["agy", "claude", "codex", "codex#2"]);
    assert_eq!(nits, [0, 1, 1, 1]);
    assert_eq!(combined.reviewers[0].verdict, None);
}

#[test]
fn exact_repeats_join_with_the_highest_priority_and_every_name() {
    let combined = first(&[
        reviewer(
            "codex",
            vec![finding(
                "./src//a.rs",
                Some(3),
                Some(" correctness "),
                Some(P2),
                "codex says",
            )],
        ),
        reviewer(
            "claude",
            vec![
                at(3, Some(P1), "claude says"),
                at(3, Some(P3), "claude again"),
            ],
        ),
    ]);
    assert_eq!(combined.findings.len(), 1);
    let f = &combined.findings[0];
    assert_eq!((f.path.as_str(), f.line), ("src/a.rs", Some(3)));
    assert_eq!(f.priority, Some(P1));
    assert_eq!(f.raised_by, ["claude", "codex"]);
    let words: Vec<&str> = f.raised.iter().map(|r| r.scenario.as_str()).collect();
    assert_eq!(words, ["claude says", "codex says", "claude again"]);
    // Lower priorities stay on the ledger as dissent.
    let dissent: Vec<_> = combined.ledger[0]
        .dissent
        .iter()
        .map(|d| (d.reviewer.as_str(), d.priority))
        .collect();
    assert_eq!(dissent, [("codex", Some(P2)), ("claude", Some(P3))]);
}

#[test]
fn a_different_path_line_or_category_is_a_different_finding() {
    let c = Some("correctness");
    let combined = first(&[
        reviewer("a", vec![finding("x.rs", Some(1), c, Some(P1), "s")]),
        reviewer("b", vec![finding("y.rs", Some(1), c, Some(P1), "s")]),
        reviewer("c", vec![finding("x.rs", Some(2), c, Some(P1), "s")]),
        reviewer(
            "d",
            vec![finding("x.rs", Some(1), Some("design"), Some(P1), "s")],
        ),
    ]);
    assert_eq!(combined.findings.len(), 4);
}

#[test]
fn a_finding_missing_part_of_its_place_is_never_joined() {
    let c = Some("correctness");
    for f in [
        finding("x.rs", None, c, Some(P1), "same"),
        finding("x.rs", Some(0), c, Some(P1), "same"),
        finding("x.rs", Some(1), None, Some(P1), "same"),
        finding("x.rs", Some(1), Some("  "), Some(P1), "same"),
        finding("x.rs", None, None, Some(P1), "same"),
        finding(" ./ ", Some(1), c, Some(P1), "same"),
    ] {
        let combined = first(&[
            reviewer("a", vec![f.clone(), f.clone()]),
            reviewer("b", vec![f.clone()]),
        ]);
        let ids: BTreeSet<&str> = combined.findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids.len(), 3, "{f:?}");
        assert_eq!(combined.ledger.len(), 3, "{f:?}");
    }
}

#[test]
fn p0_and_p1_block_unless_the_step_says_otherwise() {
    let outcome = |p| first(&[reviewer("a", vec![at(1, p, "s")])]).outcome;
    assert_eq!(outcome(Some(P0)), CombinedOutcome::Blocking);
    assert_eq!(outcome(Some(P1)), CombinedOutcome::Blocking);
    assert_eq!(outcome(Some(P2)), CombinedOutcome::Clean);
    assert_eq!(outcome(Some(P3)), CombinedOutcome::Clean);
    // Today's review-loop rule: no priority is never waved through.
    assert_eq!(outcome(None), CombinedOutcome::Blocking);

    let p1 = [reviewer("a", vec![at(1, Some(P1), "s")])];
    let p2 = [reviewer("a", vec![at(1, Some(P2), "s")])];
    assert_eq!(with_blocking(&[P0], &p1).outcome, CombinedOutcome::Clean);
    assert_eq!(with_blocking(&[P2], &p2).outcome, CombinedOutcome::Blocking);
}

#[test]
fn joining_never_stops_a_finding_from_blocking() {
    let all = [None, Some(P0), Some(P1), Some(P2), Some(P3)];
    for set in [vec![], vec![P0], vec![P0, P1], vec![P1], vec![P0, P2]] {
        for a in all {
            for b in all {
                let filed = [at(1, a, "a"), at(1, b, "b")];
                let rules = ReviewLoop {
                    blocking: set.clone(),
                    ..ReviewLoop::default()
                };
                let blocks = count_open_blocking(&rules, &filed) > 0;
                let [x, y] = filed;
                let combined =
                    with_blocking(&set, &[reviewer("a", vec![x]), reviewer("b", vec![y])]);
                let case = format!("{set:?} {a:?} {b:?}");
                assert_eq!(combined.findings.len(), 1, "{case}");
                assert_eq!(combined.findings[0].blocking, blocks, "{case}");
                assert_eq!(
                    combined.outcome == CombinedOutcome::Blocking,
                    blocks,
                    "{case}"
                );
                // The ledger's own test agrees.
                assert_eq!(
                    is_open_blocking(&rules, &combined.ledger[0]),
                    blocks,
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn a_missing_priority_does_not_replace_a_given_one() {
    let combined = first(&[
        reviewer("a", vec![at(1, None, "a")]),
        reviewer("b", vec![at(1, Some(P2), "b")]),
    ]);
    assert_eq!(combined.findings[0].priority, Some(P2));
    assert!(combined.findings[0].blocking);
}

#[test]
fn asking_for_changes_without_listing_any_is_not_clean() {
    let combined = first(&[reviewer("a", vec![]), vague("b")]);
    assert_eq!(combined.outcome, CombinedOutcome::ChangesWithoutFindings);
    assert_eq!(combined.unexplained, ["b"]);

    // Another reviewer's findings neither hide it nor are hidden by it.
    let minor = first(&[reviewer("a", vec![at(1, Some(P3), "s")]), vague("b")]);
    assert_eq!(minor.outcome, CombinedOutcome::ChangesWithoutFindings);
    let major = first(&[reviewer("a", vec![at(1, Some(P1), "s")]), vague("b")]);
    assert_eq!(major.outcome, CombinedOutcome::Blocking);
    assert_eq!(major.unexplained, ["b"]);
}

#[test]
fn a_vague_reviewer_does_not_settle_earlier_findings() {
    let one = first(&[reviewer("a", vec![at(1, Some(P1), "s")])]);
    let two = run(2, &one.ledger, &[vague("a")]);
    assert_eq!(two.ledger, one.ledger);
}

#[test]
fn no_report_is_not_clean_and_changes_no_ledger() {
    assert_eq!(first(&[]).outcome, CombinedOutcome::NoReports);
    let one = first(&[reviewer("a", vec![at(1, Some(P1), "s")])]);
    let failed = ReviewerResult {
        reviewer: "a".into(),
        report: None,
    };
    let two = run(2, &one.ledger, &[failed]);
    assert_eq!(two.outcome, CombinedOutcome::NoReports);
    assert_eq!(two.ledger, one.ledger);
    assert_eq!(
        first(&[reviewer("a", vec![])]).outcome,
        CombinedOutcome::Clean
    );
}

/// The reviewer who raised a finding fails in the next round, and another one
/// reports clean.
#[test]
fn a_missing_report_is_not_clean_and_keeps_earlier_findings_open() {
    let one = first(&[
        reviewer("a", vec![at(1, Some(P1), "s")]),
        reviewer("b", vec![]),
    ]);
    let failed = ReviewerResult {
        reviewer: "a".into(),
        report: None,
    };
    let two = run(2, &one.ledger, &[failed, reviewer("b", vec![])]);
    assert_eq!(two.outcome, CombinedOutcome::MissingReports);
    assert_eq!(two.ledger, one.ledger);
    // Once both report, the finding is settled.
    let both = [reviewer("a", vec![]), reviewer("b", vec![])];
    let three = run(3, &two.ledger, &both);
    assert_eq!(three.outcome, CombinedOutcome::Clean);
    assert_eq!(three.ledger[0].outcome, FindingOutcome::Fixed);
}

#[test]
fn a_priority_the_ledger_leaves_out_is_kept_as_dissent() {
    let combined = first(&[
        reviewer("a", vec![at(1, None, "a")]),
        reviewer("b", vec![at(1, Some(P2), "b")]),
    ]);
    let entry = &combined.ledger[0];
    assert_eq!(entry.priority, None);
    let dissent: Vec<_> = entry
        .dissent
        .iter()
        .map(|d| (&*d.reviewer, d.priority))
        .collect();
    assert_eq!(dissent, [("b", Some(P2))]);
}

#[test]
fn ids_stay_the_same_across_rounds() {
    let one = first(&[
        reviewer("a", vec![at(1, Some(P1), "one"), at(2, Some(P1), "two")]),
        reviewer("b", vec![at(1, Some(P2), "one, by b")]),
    ]);
    let ids = |c: &CombinedReview| -> Vec<(String, Option<i64>)> {
        c.findings.iter().map(|f| (f.id.clone(), f.line)).collect()
    };
    assert_eq!(
        ids(&one),
        [("F1-1".into(), Some(1)), ("F1-2".into(), Some(2))]
    );

    // Line 2 is raised again by someone else, in other words, after a fix
    // was reported; line 1 is not; line 7 is new and sorts first.
    let mut previous = one.ledger.clone();
    previous[1].outcome = FindingOutcome::Fixed;
    let two = run(
        2,
        &previous,
        &[reviewer(
            "c",
            vec![at(7, Some(P0), "new"), at(2, Some(P1), "still")],
        )],
    );
    assert_eq!(
        ids(&two),
        [("F2-1".into(), Some(7)), ("F1-2".into(), Some(2))]
    );
    let ledger: Vec<_> = two
        .ledger
        .iter()
        .map(|l| (l.id.as_str(), l.round_raised, l.outcome))
        .collect();
    assert_eq!(
        ledger,
        [
            ("F1-1", 1, FindingOutcome::Fixed),
            ("F1-2", 1, FindingOutcome::Carried),
            ("F2-1", 2, FindingOutcome::Open),
        ]
    );
    assert_eq!(two.ledger[1].raised_by, ["a", "c"]);

    // A finding that comes back a round later still has its id.
    let three = run(
        3,
        &two.ledger,
        &[reviewer("a", vec![at(1, Some(P1), "back")])],
    );
    assert_eq!(three.findings[0].id, "F1-1");
    assert_eq!(three.ledger[0].outcome, FindingOutcome::Carried);
}

#[test]
fn a_new_id_never_repeats_one_on_the_ledger() {
    let one = first(&[reviewer("a", vec![at(1, Some(P1), "s")])]);
    // The same round combined again, on top of its own ledger.
    let again = run(
        1,
        &one.ledger,
        &[reviewer(
            "a",
            vec![at(1, Some(P1), "s"), at(2, Some(P1), "t")],
        )],
    );
    let ids: Vec<&str> = again.ledger.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["F1-1", "F1-2"]);
}

#[test]
fn a_finding_without_a_place_keeps_its_id_only_with_the_same_words() {
    let loose = |s: &str| finding("x.rs", None, None, Some(P1), s);
    let one = first(&[
        reviewer("a", vec![loose("same"), loose("only a")]),
        reviewer("b", vec![loose("same")]),
    ]);
    let id_of = |c: &CombinedReview, who: &str, words: &str| {
        c.findings
            .iter()
            .find(|f| f.raised_by == [who] && f.raised[0].scenario == words)
            .map(|f| f.id.clone())
            .unwrap()
    };
    // Only `b` repeats itself: it gets its own entry back, not `a`'s twin.
    let two = run(
        2,
        &one.ledger,
        &[reviewer("b", vec![loose("same"), loose("something else")])],
    );
    assert_eq!(id_of(&two, "b", "same"), id_of(&one, "b", "same"));
    assert_eq!(id_of(&two, "b", "something else"), "F2-1");
    let open: Vec<&str> = two
        .ledger
        .iter()
        .filter(|l| l.outcome != FindingOutcome::Fixed)
        .map(|l| l.raised_by[0].as_str())
        .collect();
    assert_eq!(open, ["b", "b"]);

    // No words at all match nothing.
    let blank = first(&[reviewer("a", vec![loose("")])]);
    let next = run(2, &blank.ledger, &[reviewer("a", vec![loose("")])]);
    assert_eq!(next.findings[0].id, "F2-1");
}

#[test]
fn two_findings_never_share_one_earlier_id() {
    let loose = finding("x.rs", None, None, Some(P1), "same");
    let one = first(&[reviewer("a", vec![loose.clone()])]);
    let two = run(
        2,
        &one.ledger,
        &[
            reviewer("a", vec![loose.clone(), loose.clone()]),
            reviewer("b", vec![loose]),
        ],
    );
    let ids: BTreeSet<&str> = two.findings.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, BTreeSet::from(["F1-1", "F2-1", "F2-2"]));
    assert_eq!(two.ledger.len(), 3);
}

#[test]
fn a_repeat_without_a_priority_blocks_on_the_ledger_too() {
    let one = first(&[reviewer("a", vec![at(1, Some(P2), "s")])]);
    let two = run(2, &one.ledger, &[reviewer("a", vec![at(1, None, "s")])]);
    assert_eq!(two.outcome, CombinedOutcome::Blocking);
    assert!(is_open_blocking(&ReviewLoop::default(), &two.ledger[0]));
}

#[test]
fn the_order_reports_arrive_in_changes_nothing() {
    let panel = mixed_panel();
    let one = first(&panel);
    let mut second = panel.clone();
    second.push(reviewer(
        "zed",
        vec![
            at(4, Some(P1), "new"),
            finding("src/b.rs", None, None, None, "same words"),
        ],
    ));
    let two = run(2, &one.ledger, &second);
    for shuffled in permutations(&panel) {
        assert_eq!(first(&shuffled), one);
    }
    for shuffled in permutations(&second) {
        assert_eq!(run(2, &one.ledger, &shuffled), two);
    }
}

#[test]
fn a_repeated_name_never_takes_another_reviewers() {
    let panel = [
        reviewer("a", vec![at(1, Some(P1), "x")]),
        reviewer("a", vec![at(1, Some(P1), "y")]),
        reviewer("a#2", vec![at(1, Some(P1), "z")]),
    ];
    let combined = first(&panel);
    assert_eq!(combined.findings[0].raised_by, ["a", "a#2", "a#3"]);
    for shuffled in permutations(&panel) {
        assert_eq!(first(&shuffled), combined);
    }
}

#[test]
fn a_combined_review_round_trips_through_json() {
    let combined = first(&mixed_panel());
    let text = serde_json::to_string(&combined).unwrap();
    assert_eq!(
        serde_json::from_str::<CombinedReview>(&text).unwrap(),
        combined
    );
}
