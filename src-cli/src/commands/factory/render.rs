//! Human output for `claudette factory`. Every renderer returns the text
//! so tests can compare it whole. Fields are read leniently from JSON: the
//! app may be a version apart from the CLI.

use std::fmt::Write as _;

use serde_json::Value;

use super::Render;

/// The text a command prints: pretty JSON with `--json` (or for commands
/// with no table), else the command's table.
pub(super) fn render(kind: Render, value: &Value, json: bool) -> String {
    if json || kind == Render::Json {
        let payload = match kind {
            Render::OwnerActions => value.get("open_owner_actions").unwrap_or(&Value::Null),
            _ => value,
        };
        return format!(
            "{}\n",
            serde_json::to_string_pretty(payload).unwrap_or_default()
        );
    }
    match kind {
        Render::Json => unreachable!(),
        Render::List => factories(value),
        Render::Show => status(value),
        Render::Runs => runs(value),
        Render::Events => events(value),
        Render::OwnerActions => owner_actions(value),
        Render::Overview => overview(value),
        Render::Proposals => proposals(value),
    }
}

/// `factory overview --text`: one sentence per factory row, then the
/// inbox total. A row from an app without health prints its name and
/// status only.
fn overview(value: &Value) -> String {
    let rows = items(value);
    if rows.is_empty() {
        return "no active or paused factories\n".into();
    }
    let mut out = String::new();
    let mut total = 0;
    for row in rows {
        let needs = row.get("needs_you").and_then(Value::as_u64).unwrap_or(0);
        total += needs;
        let _ = write!(out, "{} ({})", s(row, "name"), s(row, "status"));
        if let Some(line) = row.get("health").and_then(health_line) {
            let _ = write!(out, ": {line}");
        }
        let _ = writeln!(out, " · {needs} need you");
    }
    let _ = writeln!(
        out,
        "{} waiting on you across every factory",
        plural(total, "thing", "things")
    );
    out
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("-")
}

fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn money(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_string(), |n| format!("${n:.2}"))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

fn age(seconds: i64) -> String {
    match seconds {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

fn stage_label(stage: &str) -> &str {
    match stage {
        "backlog" => "Backlog",
        "in_flight" => "In flight",
        "in_review" => "In review",
        "awaiting_approval" => "Awaiting approval",
        "done" => "Done",
        other => other,
    }
}

fn delivery_cell(f: &Value) -> String {
    let mode = f
        .get("delivery_mode")
        .and_then(Value::as_str)
        .unwrap_or("per_task_pr");
    let branch = f
        .get("integration_branch")
        .and_then(Value::as_str)
        .filter(|b| !b.is_empty());
    let mut cell = if mode == "integration_branch" || branch.is_some() {
        match branch {
            Some(b) => format!("integration ({b})"),
            None => "integration".to_string(),
        }
    } else {
        "per-task PR".to_string()
    };
    if let Some(pr) = f.get("pr_number").and_then(Value::as_i64) {
        let _ = write!(cell, "  [PR #{pr}]");
    } else if let Some(url) = f
        .get("pr_url")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
    {
        let _ = write!(cell, "  [{url}]");
    }
    cell
}

fn has_delivery_info(f: &Value) -> bool {
    f.get("delivery_mode").and_then(Value::as_str) == Some("integration_branch")
        || f.get("integration_branch")
            .and_then(Value::as_str)
            .is_some_and(|b| !b.is_empty())
        || f.get("pr_number").and_then(Value::as_i64).is_some()
        || f.get("pr_url")
            .and_then(Value::as_str)
            .is_some_and(|u| !u.is_empty())
}

fn factories(value: &Value) -> String {
    let list = items(value);
    if list.is_empty() {
        return "no factories\n".into();
    }
    let show_delivery = list.iter().any(has_delivery_info);
    let mut out = if show_delivery {
        format!(
            "{:<36}  {:<24}  {:<10}  {:<11}  {:<10}  DELIVERY\n",
            "ID", "NAME", "STATUS", "MAX WORKERS", "BUDGET"
        )
    } else {
        format!(
            "{:<36}  {:<24}  {:<10}  {:<11}  BUDGET\n",
            "ID", "NAME", "STATUS", "MAX WORKERS"
        )
    };
    for f in list {
        let max = f.get("max_workers").and_then(Value::as_i64);
        if show_delivery {
            let _ = writeln!(
                out,
                "{:<36}  {:<24}  {:<10}  {:<11}  {:<10}  {}",
                s(f, "id"),
                s(f, "name"),
                s(f, "status"),
                max.map_or("-".into(), |m| m.to_string()),
                money(f.get("budget_usd").and_then(Value::as_f64)),
                delivery_cell(f),
            );
        } else {
            let _ = writeln!(
                out,
                "{:<36}  {:<24}  {:<10}  {:<11}  {}",
                s(f, "id"),
                s(f, "name"),
                s(f, "status"),
                max.map_or("-".into(), |m| m.to_string()),
                money(f.get("budget_usd").and_then(Value::as_f64)),
            );
        }
    }
    out
}

fn task_line(t: &Value) -> String {
    let mut line = format!("  {}  {}", s(t, "id"), s(t, "title"));
    if s(t, "risk") == "risky" {
        line.push_str("  [risky]");
    }
    if t.get("blocked").and_then(Value::as_bool) == Some(true) {
        match t.get("blocked_reason").and_then(Value::as_str) {
            Some(r) => {
                let _ = write!(line, "  [blocked: {}]", first_line(r));
            }
            None => line.push_str("  [blocked]"),
        }
    }
    let waiting = items(t.get("waiting_on").unwrap_or(&Value::Null)).len();
    if waiting > 0 {
        let _ = write!(line, "  [waiting on {waiting}]");
    }
    if t.get("stalled").and_then(Value::as_bool) == Some(true) {
        line.push_str("  [stalled]");
    }
    if let Some(pr) = t.get("pr_number").and_then(Value::as_i64) {
        let _ = write!(line, "  [PR #{pr}]");
    }
    if let Some(n) = t
        .get("fix_rounds")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
    {
        let _ = write!(line, "  [fix rounds: {n}]");
    }
    if let Some(v) = t.get("latest_review_verdict").and_then(Value::as_str) {
        let _ = write!(line, "  [review: {v}]");
    }
    line
}

fn status(snap: &Value) -> String {
    let mut out = String::new();
    let spend = snap.get("spend").unwrap_or(&Value::Null);
    let _ = writeln!(out, "{}  ({})", s(snap, "name"), s(snap, "factory_id"));
    let budget = spend.get("budget_usd").and_then(Value::as_f64);
    let spent = money(spend.get("spent_usd").and_then(Value::as_f64));
    let _ = writeln!(
        out,
        "Status: {}   Workers: {}/{}   Spent: {}{}",
        s(snap, "status"),
        spend
            .get("active_workers")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        spend
            .get("max_workers")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        spent,
        budget.map_or(String::new(), |b| format!(" of {}", money(Some(b)))),
    );
    if snap.get("pause_reason").and_then(Value::as_str) == Some("starter_removed") {
        out.push_str("Paused: the person who started this factory no longer has access\n");
    }
    if let Some(line) = snap.get("health").and_then(health_line) {
        let _ = writeln!(out, "Health: {line}");
    }
    let _ = writeln!(out, "Lead workspace: {}", s(snap, "lead_workspace_id"));
    if let Some(branch) = snap
        .get("integration_branch")
        .and_then(Value::as_str)
        .filter(|b| !b.is_empty())
    {
        let _ = writeln!(out, "Delivery: integration branch ({branch})");
    } else if snap.get("delivery_mode").and_then(Value::as_str) == Some("integration_branch") {
        out.push_str("Delivery: integration branch\n");
    }
    match (
        snap.get("pr_number").and_then(Value::as_i64),
        snap.get("pr_url")
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty()),
    ) {
        (Some(n), Some(u)) => {
            let _ = writeln!(out, "Pull request: #{n} ({u})");
        }
        (Some(n), None) => {
            let _ = writeln!(out, "Pull request: #{n}");
        }
        (None, Some(u)) => {
            let _ = writeln!(out, "Pull request: {u}");
        }
        (None, None) => {}
    }
    if let Some(why) = snap.get("lead_stall").and_then(stall_line) {
        let _ = writeln!(out, "Lead: {why}");
    }
    match spend.get("blocked_by").and_then(Value::as_str) {
        Some(why) => {
            let _ = writeln!(out, "New runs: blocked ({why})");
        }
        None => out.push_str("New runs: allowed\n"),
    }
    for col in items(snap.get("stages").unwrap_or(&Value::Null)) {
        let tasks = items(col.get("tasks").unwrap_or(&Value::Null));
        let total = col
            .get("total")
            .and_then(Value::as_u64)
            .unwrap_or(tasks.len() as u64);
        let _ = writeln!(out, "\n{} ({total})", stage_label(s(col, "stage")));
        for t in tasks {
            let _ = writeln!(out, "{}", task_line(t));
            if let Some(why) = t.get("stall").and_then(stall_line) {
                let _ = writeln!(out, "      {why}");
            }
        }
        if total > tasks.len() as u64 {
            let _ = writeln!(out, "  … {} more", total - tasks.len() as u64);
        }
    }
    let active = items(snap.get("active_runs").unwrap_or(&Value::Null));
    if !active.is_empty() {
        let _ = writeln!(out, "\nActive runs ({})", active.len());
        for r in active {
            let mut overdue = if r.get("overdue").and_then(Value::as_bool) == Some(true) {
                "  [overdue]".to_string()
            } else {
                String::new()
            };
            if r.get("silent").and_then(Value::as_bool) == Some(true) {
                let quiet = r.get("silent_seconds").and_then(Value::as_i64).unwrap_or(0);
                let _ = write!(overdue, "  [silent {}]", age(quiet));
            }
            let _ = writeln!(
                out,
                "  {}  {:<18}  {:<16}  task {}  {}{overdue}",
                s(r, "id"),
                s(r, "role"),
                s(r, "status"),
                s(r, "task_id"),
                age(r.get("age_seconds").and_then(Value::as_i64).unwrap_or(0)),
            );
        }
    }
    let total = snap
        .get("open_owner_actions_total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if total > 0 {
        let _ = writeln!(out, "\nOpen owner actions ({total})");
        out.push_str(&event_lines(snap.get("open_owner_actions"), "#"));
    }
    let decisions = items(snap.get("recent_decisions").unwrap_or(&Value::Null));
    if !decisions.is_empty() {
        out.push_str("\nRecent decisions\n");
        out.push_str(&event_lines(snap.get("recent_decisions"), "D"));
    }
    out
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A `FactoryHealth` as one sentence. `None` for a value that is not one.
fn health_line(health: &Value) -> Option<String> {
    let kind = health.get("kind")?.as_str()?;
    let d = health.get("detail").unwrap_or(&Value::Null);
    let n = |key: &str| d.get(key).and_then(Value::as_u64).unwrap_or(0);
    let secs = |key: &str| d.get(key).and_then(Value::as_i64);
    Some(match kind {
        "waiting_on_you" => {
            let mut line = format!("waiting on you: {}", plural(n("count"), "thing", "things"));
            if let Some(oldest) = secs("oldest_seconds") {
                let _ = write!(line, ", the oldest for {}", age(oldest));
            }
            if n("blocks_tasks") > 0 {
                let _ = write!(
                    line,
                    ", holding up {}",
                    plural(n("blocks_tasks"), "task", "tasks")
                );
            }
            line
        }
        "budget" => {
            let mut line = format!(
                "budget reached: {} of {}",
                money(d.get("spent_usd").and_then(Value::as_f64)),
                money(d.get("budget_usd").and_then(Value::as_f64))
            );
            if d.get("held").and_then(Value::as_bool) == Some(true) {
                line.push_str("; the lead's wakes are held");
            }
            line
        }
        "stalled" => {
            let mut line = format!("stalled: {} stuck", plural(n("count"), "thing", "things"));
            if let Some(longest) = secs("longest_seconds") {
                let why = match d.get("cause").and_then(Value::as_str) {
                    Some("run_silent") => "no output",
                    _ => "no run",
                };
                let _ = write!(line, ", {why} for {}", age(longest));
            }
            if d.get("lead").and_then(Value::as_bool) == Some(true) {
                line.push_str("; the lead is silent");
            }
            line
        }
        "capacity" => format!(
            "every worker is busy; {} waiting for a slot",
            plural(n("queued"), "task", "tasks")
        ),
        "paused" => {
            let who = if d.get("by_owner").and_then(Value::as_bool) == Some(true) {
                "paused by you"
            } else {
                "paused"
            };
            match secs("seconds") {
                Some(s) => format!("{who} for {}", age(s)),
                None => who.to_string(),
            }
        }
        "never_started" => "not started yet (a draft)".into(),
        "done" => "done".into(),
        "on_track" => match secs("eta_seconds") {
            Some(eta) => format!("on track, about {} to go", age(eta)),
            None => "on track".into(),
        },
        other => other.replace('_', " "),
    })
}

/// A `StallInfo` as one line: the cause and how long, then the suggested
/// action and the others. `None` for a value that is not one.
fn stall_line(stall: &Value) -> Option<String> {
    let cause = stall.get("cause")?.as_str()?;
    let d = stall.get("detail").unwrap_or(&Value::Null);
    let opt = |key: &str| d.get(key).and_then(Value::as_str);
    let long = age(stall.get("seconds").and_then(Value::as_i64).unwrap_or(0));
    let mut why = match cause {
        "no_run" => {
            let mut why = format!("no run for {long}");
            if d.get("workspace_gone").and_then(Value::as_bool) == Some(true) {
                why.push_str(" (workspace gone)");
            } else if let Some(end) = opt("last_run_end") {
                let _ = write!(
                    why,
                    " (last run {} {})",
                    opt("last_run_id").unwrap_or("-"),
                    end.replace('_', " ")
                );
            }
            why
        }
        "run_silent" => {
            let mut why = format!(
                "run {} has had no output for {long}",
                opt("run_id").unwrap_or("-")
            );
            if let Some(left) = d.get("deadline_in_seconds").and_then(Value::as_i64) {
                let _ = write!(why, "; deadline in {}", age(left.max(0)));
            }
            why
        }
        "waiting_on_lease" => format!(
            "waiting {long} on the {} lease {} held by run {} (task {})",
            opt("lease_kind").unwrap_or("-").replace('_', " "),
            opt("lease_resource").unwrap_or("-"),
            opt("holder_run_id").unwrap_or("-"),
            opt("holder_task_id").unwrap_or("-"),
        ),
        "waiting_on_owner" => {
            let ids: Vec<String> = items(d.get("owner_action_ids").unwrap_or(&Value::Null))
                .iter()
                .filter_map(Value::as_i64)
                .map(|id| format!("#{id}"))
                .collect();
            if d.get("approval").and_then(Value::as_bool) == Some(true) {
                format!("waiting {long} on your approval ({})", ids.join(", "))
            } else if !ids.is_empty() {
                format!("waiting {long} on your answer ({})", ids.join(", "))
            } else {
                format!(
                    "waiting {long}: run {} asks a question in its session",
                    opt("run_id").unwrap_or("-")
                )
            }
        }
        other => format!("{} for {long}", other.replace('_', " ")),
    };
    let actions: Vec<String> = items(stall.get("actions").unwrap_or(&Value::Null))
        .iter()
        .filter_map(Value::as_str)
        .map(|a| a.replace('_', " "))
        .collect();
    if let Some((first, rest)) = actions.split_first() {
        let _ = write!(why, "; suggested: {first}");
        if !rest.is_empty() {
            let _ = write!(why, " (or {})", rest.join(", "));
        }
    }
    Some(why)
}

/// `EventLine`s: decisions by `D<seq>`, owner actions by `#<event_id>`.
fn event_lines(list: Option<&Value>, prefix: &str) -> String {
    let mut out = String::new();
    for e in items(list.unwrap_or(&Value::Null)) {
        let n = if prefix == "D" {
            e.get("seq").and_then(Value::as_i64)
        } else {
            e.get("event_id").and_then(Value::as_i64)
        };
        let _ = writeln!(
            out,
            "  {prefix}{}  {}",
            n.map_or("?".into(), |n| n.to_string()),
            first_line(s(e, "summary")),
        );
    }
    out
}

fn owner_actions(snap: &Value) -> String {
    let list = items(snap.get("open_owner_actions").unwrap_or(&Value::Null));
    if list.is_empty() {
        return "no open owner actions\n".into();
    }
    let mut out = event_lines(snap.get("open_owner_actions"), "#");
    let total = snap
        .get("open_owner_actions_total")
        .and_then(Value::as_u64)
        .unwrap_or(list.len() as u64);
    if total > list.len() as u64 {
        let _ = writeln!(out, "(showing {} of {total}, newest first)", list.len());
    }
    out
}

fn runs(value: &Value) -> String {
    let list = items(value);
    if list.is_empty() {
        return "no runs\n".into();
    }
    let mut out = format!(
        "{:<36}  {:<18}  {:<12}  {:<16}  TASK\n",
        "ID", "ROLE", "KIND", "STATUS"
    );
    for r in list {
        let _ = writeln!(
            out,
            "{:<36}  {:<18}  {:<12}  {:<16}  {}",
            s(r, "id"),
            s(r, "role"),
            s(r, "role_kind"),
            s(r, "status"),
            s(r, "task_id"),
        );
    }
    out
}

fn events(value: &Value) -> String {
    let list = items(value);
    if list.is_empty() {
        return "no events\n".into();
    }
    let mut out = String::new();
    for e in list {
        let id = e.get("id").and_then(Value::as_i64).unwrap_or(0);
        let label = match e.get("seq").and_then(Value::as_i64) {
            Some(seq) => format!("D{seq} "),
            None => String::new(),
        };
        let _ = writeln!(
            out,
            "{id:>6}  {}  {:<18}  {label}{}",
            s(e, "created_at"),
            s(e, "kind"),
            first_line(e.get("body").and_then(Value::as_str).unwrap_or("")),
        );
    }
    out
}

fn proposals(value: &Value) -> String {
    let list = items(value);
    if list.is_empty() {
        return "no proposals\n".into();
    }
    let mut out = format!(
        "{:<36}  {:<10}  {:<5}  {:<36}  SUMMARY\n",
        "ID", "STATUS", "TASKS", "FACTORY"
    );
    for p in list {
        let payload = p.get("payload").unwrap_or(&Value::Null);
        let task_count = items(payload.get("tasks").unwrap_or(&Value::Null)).len();
        let summary = payload
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .or_else(|| payload.get("goal").and_then(Value::as_str))
            .map(first_line)
            .unwrap_or("-");
        let _ = writeln!(
            out,
            "{:<36}  {:<10}  {:<5}  {:<36}  {}",
            s(p, "id"),
            s(p, "status"),
            task_count,
            s(p, "factory_id"),
            summary,
        );
    }
    out
}
