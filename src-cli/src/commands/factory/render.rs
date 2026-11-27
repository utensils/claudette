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
    }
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

fn factories(value: &Value) -> String {
    let list = items(value);
    if list.is_empty() {
        return "no factories\n".into();
    }
    let mut out = format!(
        "{:<36}  {:<24}  {:<10}  {:<11}  BUDGET\n",
        "ID", "NAME", "STATUS", "MAX WORKERS"
    );
    for f in list {
        let max = f.get("max_workers").and_then(Value::as_i64);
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
    let _ = writeln!(out, "Lead workspace: {}", s(snap, "lead_workspace_id"));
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
        }
        if total > tasks.len() as u64 {
            let _ = writeln!(out, "  … {} more", total - tasks.len() as u64);
        }
    }
    let active = items(snap.get("active_runs").unwrap_or(&Value::Null));
    if !active.is_empty() {
        let _ = writeln!(out, "\nActive runs ({})", active.len());
        for r in active {
            let overdue = if r.get("overdue").and_then(Value::as_bool) == Some(true) {
                "  [overdue]"
            } else {
                ""
            };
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
