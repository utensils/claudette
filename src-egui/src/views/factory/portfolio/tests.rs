use super::*;

pub(crate) fn row(id: &str, needs: usize, spent: f64) -> FactoryOverviewRow {
    FactoryOverviewRow {
        factory_id: id.into(),
        name: id.into(),
        status: claudette::model::FactoryStatus::Active,
        lead_workspace_id: format!("{id}-lead"),
        running_agents: 0,
        awaiting_approval: 0,
        open_owner_actions: 0,
        today: Default::default(),
        health: None,
        needs_you: needs,
        needs_you_oldest_seconds: (needs > 0).then_some(600),
        workers_busy: 0,
        lanes_busy: 0,
        max_workers: 3,
        capacity_left: 3,
        done: 0,
        total: 0,
        spent_usd: spent,
        budget_usd: None,
        done_per_day: Vec::new(),
        paused_seconds: None,
        never_started: false,
        repository_id: "r".into(),
        delivery_mode: Default::default(),
        integration_branch: None,
        pr_number: None,
        pr_url: None,
    }
}

#[test]
fn portfolio_pricing_distinguishes_zero_unpriced_and_estimates() {
    let mut usage = UsageTotals {
        turns: 1,
        unpriced_turns: 1,
        ..Default::default()
    };
    assert_eq!(today([&usage].into_iter()), "—");
    usage.unpriced_turns = 0;
    assert_eq!(today([&usage].into_iter()), "$0.00");
    usage.estimated_cost = 0.1;
    usage.cost = 0.1;
    let other = UsageTotals {
        turns: 2,
        cost: 1.2,
        ..Default::default()
    };
    assert_eq!(today([&usage, &other].into_iter()), "$1.30 est.");
}

#[test]
fn portfolio_workers_only_count_running_capacity_and_caps_require_every_budget() {
    let mut live = row("a", 0, 5.3);
    live.workers_busy = 1;
    live.budget_usd = Some(30.);
    let mut paused = row("b", 1, 0.);
    paused.status = FactoryStatus::Paused;
    paused.never_started = true;
    let mut draft = row("c", 0, 0.);
    draft.never_started = true;
    assert_eq!(worker_total(&[&live, &paused, &draft]), "1/3");
    assert_eq!(worker_total(&[&paused, &draft]), "—");
    assert_eq!(spend_total(&[&live, &paused]), "$5.30 / —");
    assert_eq!(spend_total(&[&live]), "$5.30 / $30");
    assert_eq!(counts(&[live, paused, draft]), (1, 1, 1));
}

#[test]
fn portfolio_review_prefers_most_then_oldest_even_after_sort() {
    let mut rows = [row("c", 2, 2.), row("a", 1, 2.), row("b", 2, 2.)];
    rows[0].needs_you_oldest_seconds = Some(800);
    rows[1].needs_you_oldest_seconds = Some(1000);
    sort_rows(&mut rows, Sort::Spend, false);
    assert_eq!(rows.each_ref().map(|r| r.name.as_str()), ["a", "b", "c"]);
    assert_eq!(waiting(&rows)[0].name, "c");
    rows[2].needs_you_oldest_seconds = Some(600);
    assert_eq!(waiting(&rows)[0].name, "b");
}
