//! What a settled run's report holds beyond its summary, collapsed until asked for.
//! The report is agent-written JSON: nothing here trusts its shape.

use egui::{CollapsingHeader, RichText, Ui};
use serde_json::Value;

use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;

use super::para;

const NS: &str = "factory";

/// One titled group of lines.
#[derive(Debug, PartialEq)]
struct Group {
    title: &'static str,
    lines: Vec<String>,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    list(v, key)
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn joined(parts: impl IntoIterator<Item = String>) -> String {
    let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    parts.join("\n")
}

fn labelled(label: &'static str, value: String) -> String {
    if value.is_empty() {
        value
    } else {
        format!("{} {value}", tr(NS, label))
    }
}

fn check(c: &Value) -> String {
    let passed = c.get("passed").and_then(Value::as_bool).map(|p| {
        let key = if p {
            "report.check_passed"
        } else {
            "report.check_failed"
        };
        tr(NS, key)
    });
    let command = text(c, "command");
    let summary = text(c, "summary");
    if command.is_empty() && summary.is_empty() {
        return String::new();
    }
    let head = [passed.unwrap_or_default(), &command]
        .join(" ")
        .trim()
        .to_owned();
    joined([head, summary])
}

/// `reviewers` sizes a consolidated report's panel, for "raised by 2 of 3".
fn finding(f: &Value, reviewers: Option<usize>) -> String {
    let path = text(f, "path");
    let location = match f.get("line").and_then(Value::as_i64) {
        Some(n) if !path.is_empty() => format!("{path}:{n}"),
        _ => path,
    };
    let scenario = text(f, "scenario");
    let fix = text(f, "fix");
    if location.is_empty() && scenario.is_empty() && fix.is_empty() {
        return String::new();
    }
    let head = [
        text(f, "priority").to_uppercase(),
        text(f, "category"),
        location,
    ]
    .join(" ")
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
    let by = strings(f, "raisedBy");
    let (n, labels) = (by.len(), by.join(", "));
    let raised = match reviewers {
        _ if n == 0 => String::new(),
        Some(total) if total >= n => tf(
            NS,
            "report.raised_by_of",
            &[("n", &n), ("total", &total), ("labels", &labels)],
        ),
        _ => tf(NS, "report.raised_by", &[("n", &n), ("labels", &labels)]),
    };
    let from = strings(f, "sources").join(", ");
    let from = labelled("report.sources", from);
    joined([
        head,
        labelled("report.scenario", scenario),
        labelled("report.fix", fix),
        raised,
        from,
    ])
}

/// The groups a report yields, and the summary line over them.
fn parse(report: &Value, round: Option<Panel>) -> Option<(String, Vec<Group>)> {
    let lines = |key: &str, f: &dyn Fn(&Value) -> String| -> Vec<String> {
        list(report, key)
            .iter()
            .map(f)
            .filter(|s| !s.is_empty())
            .collect()
    };
    let group = |title, lines| Group { title, lines };
    let review = report.get("verdict").is_some() || report.get("blocking").is_some();
    let (summary, groups) = if review {
        let blocking = lines("blocking", &|f| finding(f, round.map(|r| r.0)));
        let nits = strings(report, "nits");
        let summary = tf(
            NS,
            "report.details_review",
            &[("blocking", &blocking.len()), ("nits", &nits.len())],
        );
        let risks = lines("risksChecked", &|r| {
            let risk = text(r, "risk");
            let status = text(r, "status");
            match (risk.is_empty(), status.is_empty()) {
                (true, _) => String::new(),
                (false, true) => risk,
                (false, false) => format!("{risk} · {status}"),
            }
        });
        // What each dropped finding was, when the round is known.
        let dropped = lines("dropped", &|d| {
            let source = text(d, "source");
            let was = round.and_then(|r| r.1.get(&source));
            let scenario = was.map(|f| text(f, "scenario")).unwrap_or_default();
            joined([
                source,
                labelled("report.scenario", scenario),
                labelled("report.dropped_reason", text(d, "reason")),
            ])
        });
        (
            summary,
            vec![
                group("report.blocking", blocking),
                group("report.nits", nits),
                group("report.risks", risks),
                group("report.dropped", dropped),
            ],
        )
    } else {
        let checks = lines("checks", &check);
        let summary = tf(NS, "report.details_worker", &[("checks", &checks.len())]);
        (
            summary,
            vec![
                group("report.checks", checks),
                group("report.unverified", strings(report, "unverified")),
                group("report.decisions", strings(report, "decisions")),
            ],
        )
    };
    let groups: Vec<_> = groups.into_iter().filter(|g| !g.lines.is_empty()).collect();
    (!groups.is_empty()).then_some((summary, groups))
}

/// A consolidated report's panel size and the findings its source ids name.
type Panel<'a> = (usize, &'a std::collections::BTreeMap<String, Value>);

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, run_id: &str, report: &Value) {
    show_in_round(ui, t, run_id, report, None);
}

pub(super) fn show_in_round(
    ui: &mut Ui,
    t: &ThemeTokens,
    run_id: &str,
    report: &Value,
    round: Option<Panel>,
) {
    let Some((summary, groups)) = parse(report, round) else {
        return;
    };
    let summary = RichText::new(summary)
        .font(Type::Caption.font())
        .color(t.c.text_muted);
    CollapsingHeader::new(summary)
        .id_salt(("run-report", run_id))
        .show(ui, |ui| {
            for g in groups {
                let title = tf(NS, g.title, &[("n", &g.lines.len())]);
                para(ui, title, Type::BodyStrong, t.c.text_primary);
                if g.title == "report.dropped" {
                    let hint = tr(NS, "report.dropped_hint");
                    para(ui, hint, Type::Caption, t.c.text_muted);
                }
                for line in g.lines {
                    para(ui, line, Type::Caption, t.c.text_primary);
                    ui.add_space(4.0);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_yield_only_what_they_carry() {
        assert!(parse(&json!({ "summary": "done" }), None).is_none());
        assert!(parse(&json!({ "verdict": "approve", "blocking": [{}] }), None).is_none());
        let (_, groups) = parse(
            &json!({
                "verdict": "changes_requested",
                "blocking": [{ "path": "a.rs", "line": 3, "priority": "p1", "scenario": "boom" }],
                "nits": ["", "name"],
            }),
            None,
        )
        .unwrap();
        assert_eq!(groups.len(), 2);
        assert!(groups[0].lines[0].starts_with("P1 a.rs:3\n"));
        assert_eq!(groups[1].lines, ["name"]);
        let (_, groups) = parse(
            &json!({ "checks": [{ "command": "make", "passed": true }] }),
            None,
        )
        .unwrap();
        assert!(groups[0].lines[0].ends_with("make"));
    }
}
