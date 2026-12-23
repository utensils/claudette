//! Number formatting and the copy-to-clipboard text of each
//! block.

use super::spec::{
    Cell, ChartSpec, ChoiceSpec, DecisionSpec, MetricsSpec, StatusSpec, TableColumn,
};
use crate::i18n::word;

/// U+2212, the real minus sign.
pub const MINUS: char = '\u{2212}';

/// Insert `,` thousands separators into a run of ASCII digits.
fn group(int: &str) -> String {
    let b = int.as_bytes();
    let mut out = String::with_capacity(int.len() + int.len() / 3);
    for (i, c) in b.iter().enumerate() {
        if i > 0 && (b.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*c as char);
    }
    out
}

/// `|n|` with at most `frac` fraction digits, trailing zeros dropped,
/// grouped (`Intl.NumberFormat("en-US", { maximumFractionDigits })`).
fn fixed(n: f64, frac: usize) -> String {
    let s = format!("{n:.frac$}");
    let (int, dec) = s.split_once('.').unwrap_or((&s, ""));
    let dec = dec.trim_end_matches('0');
    if dec.is_empty() {
        group(int)
    } else {
        format!("{}.{dec}", group(int))
    }
}

/// `|n|` to three significant digits in plain notation (only used below 0.01).
fn significant3(n: f64) -> String {
    let sci = format!("{n:.2e}");
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if exp >= 0 {
        return fixed(n, 2);
    }
    let zeros = (-exp - 1) as usize;
    format!("0.{}{digits}", "0".repeat(zeros))
}

/// A number for display, with a real minus sign (−). Keeps small non-zero
/// values legible instead of collapsing them to "0", and never emits "−0".
pub fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return n.to_string();
    }
    let clean = if n == 0.0 { 0.0 } else { n };
    let body = if clean != 0.0 && clean.abs() < 0.01 {
        significant3(clean.abs())
    } else {
        fixed(clean.abs(), 2)
    };
    if clean < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0') {
        format!("{MINUS}{body}")
    } else {
        body
    }
}

/// `41.2s`, `96%`, `8.7 min`: one-character units hug the number.
pub fn with_unit(text: &str, unit: Option<&str>) -> String {
    match unit {
        None | Some("") => text.to_string(),
        Some(u) if u.encode_utf16().count() == 1 => format!("{text}{u}"),
        Some(u) => format!("{text} {u}"),
    }
}

/// `+0.4`, `−0.3`, `0` for change columns.
pub fn format_signed(n: f64) -> String {
    let f = format_number(n);
    if n > 0.0 && f != "0" {
        format!("+{f}")
    } else {
        f
    }
}

/// JS `String(n)` for a finite number: the shortest round-trip digits, plain
/// between 1e-7 and 1e21, exponent form outside.
pub fn js_number(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    if !n.is_finite() {
        return if n.is_nan() {
            "NaN".into()
        } else if n > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    let a = n.abs();
    if (1e-7..1e21).contains(&a) {
        return format!("{n}");
    }
    let s = format!("{n:e}");
    match s.split_once('e') {
        Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
        _ => s,
    }
}

/// `String(value)` of a table cell, as CSV and sorting read it.
pub fn cell_string(c: &Cell) -> String {
    match c {
        Cell::Null => String::new(),
        Cell::Str(s) => s.clone(),
        Cell::Num(n) => js_number(*n),
        Cell::Bool(b) => b.to_string(),
    }
}

fn csv_field(text: &str) -> String {
    if text.contains(['"', ',', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// `toCsv`: the header (with units) then one line per row.
pub fn to_csv(columns: &[TableColumn], rows: &[&Vec<Cell>]) -> String {
    let header: Vec<String> = columns
        .iter()
        .map(|c| {
            csv_field(&match &c.unit {
                Some(u) => format!("{} ({u})", c.label),
                None => c.label.clone(),
            })
        })
        .collect();
    let mut lines = vec![header.join(",")];
    for row in rows {
        lines.push(
            row.iter()
                .map(|c| csv_field(&cell_string(c)))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    lines.join("\n")
}

/// A chart's data as CSV: one row per x, one column per series.
pub fn chart_csv(spec: &ChartSpec) -> String {
    let mut columns = vec![TableColumn::plain("x", "x")];
    for (i, s) in spec.series.iter().enumerate() {
        let mut c = TableColumn::plain(&format!("s{i}"), &s.name);
        c.unit = s.unit.clone();
        columns.push(c);
    }
    let rows: Vec<Vec<Cell>> = spec
        .x
        .iter()
        .enumerate()
        .map(|(xi, x)| {
            std::iter::once(Cell::Str(x.clone()))
                .chain(spec.series.iter().map(|s| Cell::Num(s.values[xi])))
                .collect()
        })
        .collect();
    to_csv(&columns, &rows.iter().collect::<Vec<_>>())
}

/// Metric tiles as a Markdown list.
pub fn metrics_markdown(spec: &MetricsSpec) -> String {
    spec.items
        .iter()
        .map(|m| match &m.delta {
            Some(d) => format!("- {}: {} ({d})", m.label, m.value),
            None => format!("- {}: {}", m.label, m.value),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Status rows as a Markdown list.
pub fn status_markdown(spec: &StatusSpec) -> String {
    spec.items
        .iter()
        .map(|s| match &s.meta {
            Some(m) => format!("- {}: {} · {m}", s.name, s.state),
            None => format!("- {}: {}", s.name, s.state),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A decision record as Markdown.
pub fn decision_markdown(spec: &DecisionSpec) -> String {
    let mut lines = vec![
        format!(
            "- {}: {}",
            word!("chat", "rich_block_decision_decided"),
            spec.decided
        ),
        format!(
            "- {}: {}",
            word!("chat", "rich_block_decision_because"),
            spec.because
        ),
    ];
    if !spec.rejected.is_empty() {
        lines.push(format!(
            "- {}: {}",
            word!("chat", "rich_block_decision_rejected"),
            spec.rejected.join("; ")
        ));
    }
    if let Some(r) = &spec.revisit_if {
        lines.push(format!(
            "- {}: {r}",
            word!("chat", "rich_block_decision_revisit_if")
        ));
    }
    lines.join("\n")
}

/// A choice's options as a Markdown table.
pub fn choice_markdown(spec: &ChoiceSpec) -> String {
    let esc = |s: &str| s.replace('|', "\\|");
    let head: Vec<String> = std::iter::once(String::new())
        .chain(
            spec.options
                .iter()
                .map(|o| format!("{} · {}", o.id, o.name)),
        )
        .map(|s| esc(&s))
        .collect();
    let line = |cells: &[String]| format!("| {} |", cells.join(" | "));
    let mut out = vec![
        line(&head),
        line(&head.iter().map(|_| "---".to_string()).collect::<Vec<_>>()),
    ];
    for (ci, c) in spec.criteria.iter().enumerate() {
        let row: Vec<String> = std::iter::once(c.clone())
            .chain(spec.options.iter().map(|o| o.cells[ci].clone()))
            .map(|s| esc(&s))
            .collect();
        out.push(line(&row));
    }
    out.join("\n")
}
