use super::*;

fn s(risk: TaskRisk, cost_usd: f64, hours: f64) -> TaskSample {
    TaskSample {
        risk,
        cost_usd,
        hours,
        runs: 3,
    }
}

fn routine(cost: f64, hours: f64) -> TaskSample {
    s(TaskRisk::Routine, cost, hours)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn quantiles_interpolate() {
    let v = [4.0, 1.0, 3.0, 2.0, 5.0];
    assert!(close(quantile(&v, 0.25), 2.0));
    assert!(close(quantile(&v, 0.75), 4.0));
    assert!(close(quantile(&[1.0, 2.0], 0.25), 1.25));
    assert!(close(quantile(&[7.0], 0.75), 7.0));
}

#[test]
fn no_estimate_under_the_sample_floor_or_for_an_empty_plan() {
    let four: Vec<_> = (1..=4).map(|i| routine(i as f64, 1.0)).collect();
    assert_eq!(estimate_from_samples(&four, 9, 2, 4), None);
    let five: Vec<_> = (1..=5).map(|i| routine(i as f64, 1.0)).collect();
    assert!(estimate_from_samples(&five, 9, 2, 4).is_some());
    assert_eq!(estimate_from_samples(&five, 0, 0, 4), None);
}

/// Fixed samples, expected figures worked out by hand.
#[test]
fn fixed_sample_table() {
    // Routine costs 2,4,6,8,10 (p25 4, p75 8); hours 1..5 (p25 2, p75 4).
    let mut samples: Vec<_> = (1..=5).map(|i| routine(2.0 * i as f64, i as f64)).collect();
    struct Case {
        tasks: usize,
        risky: usize,
        workers: i64,
        usd: (f64, f64),
        hours: (f64, f64),
    }
    let pooled = [
        // 10 routine tasks, 4 workers.
        Case {
            tasks: 10,
            risky: 0,
            workers: 4,
            usd: (40.0, 80.0),
            hours: (5.0, 10.0),
        },
        // Too few risky samples: risky tasks use the pooled figures.
        Case {
            tasks: 10,
            risky: 3,
            workers: 4,
            usd: (40.0, 80.0),
            hours: (5.0, 10.0),
        },
        // Fewer tasks than workers: one task per worker at most.
        Case {
            tasks: 2,
            risky: 0,
            workers: 8,
            usd: (8.0, 16.0),
            hours: (2.0, 4.0),
        },
        // A worker limit below 1 counts as 1.
        Case {
            tasks: 1,
            risky: 0,
            workers: 0,
            usd: (4.0, 8.0),
            hours: (2.0, 4.0),
        },
    ];
    for c in &pooled {
        let e = estimate_from_samples(&samples, c.tasks, c.risky, c.workers).unwrap();
        assert!(
            close(e.low_usd, c.usd.0) && close(e.high_usd, c.usd.1),
            "{:?}",
            e
        );
        assert!(
            close(e.low_hours, c.hours.0) && close(e.high_hours, c.hours.1),
            "{:?}",
            e
        );
        assert_eq!(e.sample_runs, 15);
    }
    // Three risky samples: costs 20,30,40 (p25 25, p75 35); hours 10 each.
    samples.extend([20.0, 30.0, 40.0].map(|c| s(TaskRisk::Risky, c, 10.0)));
    let e = estimate_from_samples(&samples, 4, 2, 2).unwrap();
    // 2 routine * (4..8) + 2 risky * (25..35) = 58..86.
    assert!(close(e.low_usd, 58.0) && close(e.high_usd, 86.0), "{e:?}");
    // (2*2 + 2*10) / 2 = 12 ; (2*4 + 2*10) / 2 = 14.
    assert!(
        close(e.low_hours, 12.0) && close(e.high_hours, 14.0),
        "{e:?}"
    );
    assert_eq!(e.sample_runs, 24);
}

#[test]
fn samples_are_this_repositorys_done_tasks() {
    use crate::factory::runs::{RunOutcome, mark_running, settle_run};
    use crate::factory::test_support::*;
    use crate::model::RoleKind;
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "done");
    let open_task = add_task(&db, &f, "open");
    let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", "s1").unwrap();
    db.upsert_turn_usage(&usage("m1", "s1", Some(1.5))).unwrap();
    settle_run(&db, &run.id, RunOutcome::Stopped { reason: None }).unwrap();
    force_stage(&db, &t, TaskStage::Done);
    plan_ok(&db, &f, Some(&open_task), RoleKind::Implement);

    let got = repository_samples(&db, "r1").unwrap();
    assert_eq!(got.len(), 1);
    assert!(close(got[0].cost_usd, 1.5));
    assert_eq!(got[0].runs, 1);
    assert!(repository_samples(&db, "r2").unwrap().is_empty());
    // One sample is under the floor.
    assert_eq!(factory_setup_estimate(&db, "r1", 3, 0, 2).unwrap(), None);
}
