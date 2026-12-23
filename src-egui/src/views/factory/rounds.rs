//! The review rounds: a row per round that opens to its findings ledger, and
//! the loop's question when it waits on you.

use egui::{CollapsingHeader, RichText, Ui, vec2};

use claudette::factory::review_rounds::{LoopAnswer, ReviewRoundDetail, RoundFindingDetail};
use claudette::model::ReviewVerdict;
use claudette::model::factory_review_loop::{
    FindingOutcome, LedgerFinding, LoopReason, RoundReviewer,
};

use super::{meta, model, para};
use crate::backend::factory::FactoryCmd;
use crate::factory_state::FactoryAction;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::primitives::{Button, label, text_font};

const NS: &str = "factoryDetail";

fn outcome_label(o: FindingOutcome) -> &'static str {
    tr(
        NS,
        match o {
            FindingOutcome::Open => "rounds.outcome_open",
            FindingOutcome::Fixed => "rounds.outcome_fixed",
            FindingOutcome::Declined => "rounds.outcome_declined",
            FindingOutcome::Deferred => "rounds.outcome_deferred",
            FindingOutcome::Carried => "rounds.outcome_carried",
        },
    )
}

fn location(f: &LedgerFinding) -> String {
    f.line
        .map_or_else(|| f.path.clone(), |l| format!("{}:{l}", f.path))
}

fn detail<'a>(r: &'a ReviewRoundDetail, id: &str) -> Option<&'a RoundFindingDetail> {
    r.finding_details.iter().find(|d| d.id == id)
}

fn outcome(r: &ReviewRoundDetail, f: &LedgerFinding) -> FindingOutcome {
    detail(r, &f.id).map_or(f.outcome, |d| d.outcome)
}

fn cell(r: &RoundReviewer, resolved: bool) -> String {
    if r.blocking > 0 {
        let count = ("count", &r.blocking as &dyn std::fmt::Display);
        return match r.categories.as_slice() {
            [one] => tf(
                NS,
                "rounds.cell_blocking_category",
                &[count, ("category", one)],
            ),
            _ => tf(NS, "rounds.cell_blocking", &[count]),
        };
    }
    let key = match r.verdict {
        Some(ReviewVerdict::Approve) => "rounds.cell_approve",
        Some(ReviewVerdict::ChangesRequested) => "rounds.cell_changes",
        None if resolved => "rounds.cell_no_report",
        None => "rounds.cell_reading",
    };
    tr(NS, key).to_owned()
}

/// What became of the findings a round raised (`mergedText`).
fn merged(r: &ReviewRoundDetail) -> String {
    if !r.resolved {
        return tr(NS, "rounds.merged_pending").to_owned();
    }
    let in_round = |f: &&LedgerFinding| r.record.findings.contains(&f.id);
    // One the loop in force does not block on is not a blocker.
    let waved = r
        .ledger
        .iter()
        .filter(in_round)
        .filter(|f| detail(r, &f.id).is_some_and(|d| d.blocking == Some(false)))
        .count();
    let blocking = r.record.merged.blocking.saturating_sub(waved as u32);
    if blocking == 0 {
        return tr(NS, "rounds.cell_approve").to_owned();
    }
    let mut out = tf(NS, "rounds.cell_blocking", &[("count", &blocking)]);
    let raised: Vec<&LedgerFinding> = r
        .ledger
        .iter()
        .filter(|f| in_round(f) || f.round_raised == r.record.round)
        .collect();
    let shared: Vec<usize> = raised
        .iter()
        .map(|f| f.raised_by.len())
        .filter(|n| *n > 1)
        .collect();
    if let Some(most) = shared.iter().max() {
        let key = if *most == 2 {
            "rounds.shared_two"
        } else {
            "rounds.shared_many"
        };
        let note = tf(NS, key, &[("shared", &shared.len()), ("n", most)]);
        out = format!("{out} ({note})");
    }
    let open: Vec<_> = raised
        .iter()
        .filter(|f| outcome(r, f) == FindingOutcome::Open)
        .collect();
    if !open.is_empty() && open.iter().all(|f| f.on_fix_code) {
        let round = r.record.round.saturating_sub(1).max(1);
        return format!(
            "{out}, {}",
            tf(NS, "rounds.on_fix_of", &[("round", &round)])
        );
    }
    let mut counts: Vec<(FindingOutcome, usize)> = Vec::new();
    for o in raised.iter().map(|f| outcome(r, f)) {
        if o == FindingOutcome::Open {
            continue;
        }
        match counts.iter_mut().find(|c| c.0 == o) {
            Some(c) => c.1 += 1,
            None => counts.push((o, 1)),
        }
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|&(o, n)| match counts.len() {
            1 => outcome_label(o).to_owned(),
            _ => format!("{n} {}", outcome_label(o)),
        })
        .collect();
    if parts.is_empty() {
        out
    } else {
        format!("{out} → {}", parts.join(", "))
    }
}

/// Everything a ledger entry says below its head line.
fn finding_lines(r: &ReviewRoundDetail, f: &LedgerFinding) -> Vec<String> {
    let d = detail(r, &f.id);
    let priority = d.and_then(|d| d.priority).or(f.priority);
    let priority = priority.map(|p| format!("{p:?}")).unwrap_or_default();
    let now = outcome(r, f);
    let mut state = if now == FindingOutcome::Open && d.and_then(|d| d.blocking) == Some(false) {
        tr(NS, "rounds.not_blocking").to_owned()
    } else {
        outcome_label(now).to_owned()
    };
    if let Some(round) = d.and_then(|d| d.addressed_after_round) {
        let after = tf(NS, "rounds.fixed_after", &[("round", &round)]);
        state = format!("{state} · {after}");
    }
    let head = [f.id.clone(), priority, location(f), state];
    let head: Vec<_> = head.into_iter().filter(|s| !s.is_empty()).collect();
    let mut out = vec![head.join(" · "), f.scenario.clone()];
    if !f.raised_by.is_empty() {
        let who = f.raised_by.join(", ");
        out.push(tf(NS, "rounds.raised_by", &[("who", &who)]));
    }
    for x in &f.dissent {
        let priority = x.priority.map(|p| format!("{p:?}")).unwrap_or_default();
        let key = if x.dropped {
            "rounds.dissent_dropped"
        } else {
            "rounds.dissent_lower"
        };
        let mut line = tf(NS, key, &[("who", &x.reviewer), ("priority", &priority)]);
        if let Some(reason) = &x.reason {
            line = format!("{line}: {reason}");
        }
        out.push(line);
    }
    if f.on_fix_code {
        out.push(tr(NS, "rounds.on_fix_code").to_owned());
    }
    out.extend(f.reason.clone());
    out.retain(|s| !s.is_empty());
    out
}

/// Label and value pairs of a round's growth, and its cost under `cost_key`.
fn numbers(
    ui: &mut Ui,
    t: &ThemeTokens,
    r: &ReviewRoundDetail,
    cost: Option<f64>,
    cost_key: &'static str,
) {
    let mut rows = Vec::new();
    if let Some(g) = &r.record.growth {
        let lines = |n: u64| tf(NS, "ask.lines", &[("count", &n)]);
        rows.push((tr(NS, "ask.original"), lines(g.original_lines)));
        rows.push((tr(NS, "ask.fixes"), lines(g.fix_lines)));
        let of = [
            ("n", &g.blocking_on_fix_code as &dyn std::fmt::Display),
            ("total", &g.blocking),
        ];
        rows.push((tr(NS, "ask.on_fix_code"), tf(NS, "ask.of", &of)));
    }
    if let Some(c) = cost {
        rows.push((tr(NS, cost_key), model::usd(c)));
    }
    for (name, value) in rows {
        meta(ui, format!("{name}  {value}"), t.c.text_dim);
    }
}

fn lead_take(ui: &mut Ui, t: &ThemeTokens, r: &ReviewRoundDetail) {
    if let Some(take) = &r.lead_take {
        let line = tf(NS, "ask.lead_take", &[("text", &take.text)]);
        para(ui, line, Type::Caption, t.c.text_muted);
    }
}

pub fn list(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    fid: &str,
    task_id: &str,
    rounds: &[ReviewRoundDetail],
) {
    for r in rounds {
        let n = r.record.round;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 4.0);
            let title = tf(NS, "rounds.round", &[("round", &n)]);
            label(
                ui,
                text_font(title, mono(12.0, Weight::SemiBold), t.c.text_primary),
            );
            for rev in &r.record.reviewers {
                let name = rev.label.trim_end_matches("/default");
                let color = match rev.verdict {
                    _ if rev.blocking > 0 => t.c.diff_removed_text,
                    Some(ReviewVerdict::Approve) => t.c.diff_added_text,
                    _ => t.c.text_muted,
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    meta(ui, name.to_owned(), t.c.text_dim);
                    meta(ui, cell(rev, r.resolved), color);
                });
            }
            let line = format!("{}: {}", tr(NS, "rounds.merged"), merged(r));
            meta(ui, line, t.c.text_muted);
            if let Some(c) = r.round_cost_usd.or(r.cost_usd) {
                meta(ui, model::usd(c), t.c.text_dim);
            }
        });
        let ledger = RichText::new(tf(NS, "rounds.round", &[("round", &n)]))
            .font(Type::Caption.font())
            .color(t.c.text_muted);
        CollapsingHeader::new(ledger)
            .id_salt(("round-ledger", task_id, n))
            .show(ui, |ui| {
                lead_take(ui, t, r);
                if r.ledger.is_empty() {
                    let empty = tr(NS, "rounds.ledger_empty");
                    para(ui, empty, Type::Caption, t.c.text_muted);
                }
                for f in &r.ledger {
                    for (i, line) in finding_lines(r, f).into_iter().enumerate() {
                        let color = if i == 0 {
                            t.c.text_primary
                        } else {
                            t.c.text_muted
                        };
                        para(ui, line, Type::Caption, color);
                    }
                    ui.add_space(4.0);
                }
                numbers(ui, t, r, r.round_cost_usd, "rounds.cost");
            });
        if let Some(allowed) = r.rounds_allowed {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let args = [
                    ("counted", &r.rounds_counted as &dyn std::fmt::Display),
                    ("allowed", &allowed),
                ];
                meta(ui, tf(NS, "rounds.of_allowed", &args), t.c.text_dim);
                if r.overridden {
                    super::chip(ui, t, tr(NS, "loop.overridden"));
                }
            });
        }
        if r.waiting && r.ask_open {
            question(ui, s, t, (fid, task_id), r, rounds);
        }
        ui.add_space(10.0);
    }
}

fn reason_line(reason: &LoopReason) -> String {
    match reason {
        LoopReason::RoundCap { rounds } => tf(NS, "ask.reason_round_cap", &[("rounds", rounds)]),
        LoopReason::NoReports { rounds } => tf(NS, "ask.reason_no_reports", &[("rounds", rounds)]),
        LoopReason::Growth { rules } => {
            let names: Vec<String> = rules
                .iter()
                .map(|r| {
                    let key = format!("ask.rule_{}", r.as_str());
                    crate::i18n::try_t(NS, &key)
                        .map_or_else(|| r.as_str().to_owned(), str::to_owned)
                })
                .collect();
            tf(NS, "ask.reason_growth", &[("rules", &names.join(", "))])
        }
    }
}

/// `ReviewLoopAsk`: the owner's answer to a round that waits on them.
fn question(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    (fid, task_id): (&str, &str),
    r: &ReviewRoundDetail,
    rounds: &[ReviewRoundDetail],
) {
    let title = s
        .factory
        .snapshot(fid)
        .and_then(|snap| snap.task(task_id))
        .map(|task| task.title.clone())
        .unwrap_or_default();
    let done = if r.rounds_counted > 0 {
        r.rounds_counted
    } else {
        r.record.round
    };
    let w = ui.available_width();
    crate::ui::primitives::surface(ui, t, crate::ui::primitives::Level::Raised, 12.0, |ui| {
        ui.set_width(w - 26.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        let count = |key, n: u32| tf(NS, key, &[("count", &n)]);
        let head = tf(
            NS,
            "ask.title",
            &[
                ("title", &title),
                ("rounds", &count("ask.rounds_done", done)),
                ("left", &count("ask.blocking_left", r.open_blocking)),
            ],
        );
        para(ui, head, Type::BodyStrong, t.c.badge_ask);
        if let Some(reason) = &r.waiting_reason {
            para(ui, reason_line(reason), Type::Caption, t.c.text_muted);
        }
        for f in r
            .ledger
            .iter()
            .filter(|f| outcome(r, f) == FindingOutcome::Open)
        {
            let priority = f.priority.map(|p| format!("{p:?} · ")).unwrap_or_default();
            let line = format!("{priority}{} · {}", location(f), f.scenario);
            para(ui, line, Type::Caption, t.c.text_primary);
        }
        let cost = rounds.iter().filter_map(|r| r.round_cost_usd).sum();
        numbers(ui, t, r, r.record.growth.as_ref().map(|_| cost), "ask.cost");
        lead_take(ui, t, r);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            for a in &r.options {
                let label = match a {
                    LoopAnswer::RunRound => tf(NS, "ask.run_round", &[("round", &(done + 1))]),
                    LoopAnswer::Accept => tr(NS, "ask.accept").to_owned(),
                    LoopAnswer::TakeOver => tr(NS, "ask.take_over").to_owned(),
                };
                if Button::new(&label).small().show(ui, t).clicked() {
                    s.act(Action::Factory(FactoryAction::Run(
                        FactoryCmd::AnswerLoop {
                            factory_id: fid.to_owned(),
                            task_id: task_id.to_owned(),
                            answer: *a,
                        },
                    )));
                }
            }
            let change = tr(NS, "ask.change_loop");
            if Button::ghost(change).small().show(ui, t).clicked() {
                let id = super::review_setup::open_override(task_id);
                ui.data_mut(|d| d.insert_temp(id, true));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn round(ledger: serde_json::Value) -> ReviewRoundDetail {
        serde_json::from_value(json!({
            "round": 2, "findings": ["f1"], "merged": { "blocking": 1 }, "resolved": true,
            "abandoned": false, "loop_on": true, "open_blocking": 0, "ask_open": false,
            "ledger": ledger,
        }))
        .unwrap()
    }

    #[test]
    fn a_round_says_what_became_of_its_findings() {
        let finding = |outcome: &str| {
            json!([{ "id": "f1", "round_raised": 2, "path": "a.rs", "line": 3, "scenario": "boom",
                "raised_by": ["x", "y"], "dissent": [], "on_fix_code": false,
                "outcome": outcome }])
        };
        let r = round(finding("fixed"));
        assert_eq!(merged(&r), "1 blocking (1 raised by two) → fixed");
        let lines = finding_lines(&r, &r.ledger[0]);
        assert_eq!(lines, ["f1 · a.rs:3 · fixed", "boom", "Raised by x, y"]);
        assert_eq!(merged(&round(json!([]))), "1 blocking");
        let cap = LoopReason::RoundCap { rounds: 3 };
        assert_eq!(
            reason_line(&cap),
            "The loop's 3 rounds without asking are used up."
        );
    }
}
