//! Table data rules: numeric columns, stable
//! sorting, cell tones and rows read from a workspace CSV or JSON file.

use std::cmp::Ordering;

use serde_json::Value;

use super::format::cell_string;
use super::spec::{Cell, ColumnTone, SortDir, TableColumn, TableSort};

/// Most rows a `source` file may feed one table.
pub const SOURCE_ROW_LIMIT: usize = 5000;

/// A column is numeric when every non-empty cell is a number (and one is).
pub fn is_numeric_column(rows: &[Vec<Cell>], col: usize) -> bool {
    let mut seen = false;
    for row in rows {
        match row.get(col) {
            None | Some(Cell::Null) => {}
            Some(Cell::Num(_)) => seen = true,
            Some(_) => return false,
        }
    }
    seen
}

/// `localeCompare(…, { numeric: true })`, approximated: runs of digits
/// compare by value, other text case-insensitively, then by case.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return case_tiebreak(a, b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(ch) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(ch);
                        it.next();
                    }
                    n
                };
                let (na, nb) = (take(&mut x), take(&mut y));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// ICU puts lower case before upper case when the letters tie.
fn case_tiebreak(a: &str, b: &str) -> Ordering {
    for (c, d) in a.chars().zip(b.chars()) {
        if c != d {
            return match (c.is_lowercase(), d.is_lowercase()) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => c.cmp(&d),
            };
        }
    }
    Ordering::Equal
}

fn compare_cells(a: &Cell, b: &Cell) -> Ordering {
    match (a, b) {
        (Cell::Num(x), Cell::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        _ => natural_cmp(&cell_string(a), &cell_string(b)),
    }
}

/// Row order after a stable sort; empty cells always go last whatever the
/// direction. `None` keeps the given order.
pub fn sort_rows(
    rows: &[Vec<Cell>],
    columns: &[TableColumn],
    sort: Option<&TableSort>,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    let Some(sort) = sort else {
        return order;
    };
    let Some(col) = columns.iter().position(|c| c.key == sort.key) else {
        return order;
    };
    let null = Cell::Null;
    order.sort_by(|&i, &j| {
        let a = rows[i].get(col).unwrap_or(&null);
        let b = rows[j].get(col).unwrap_or(&null);
        match (a.is_empty(), b.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => {
                let o = compare_cells(a, b);
                if sort.dir == SortDir::Asc {
                    o
                } else {
                    o.reverse()
                }
            }
        }
    });
    order
}

/// Next sort after clicking a header: same column flips, a new one starts
/// descending for numbers (biggest first) and ascending for text.
pub fn next_sort(current: Option<&TableSort>, key: &str, numeric: bool) -> TableSort {
    match current {
        Some(c) if c.key == key => TableSort {
            key: key.into(),
            dir: if c.dir == SortDir::Asc {
                SortDir::Desc
            } else {
                SortDir::Asc
            },
        },
        _ => TableSort {
            key: key.into(),
            dir: if numeric { SortDir::Desc } else { SortDir::Asc },
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellTone {
    Good,
    Bad,
}

/// Which way a change cell leans, given the column's declared tone.
pub fn cell_tone(value: &Cell, tone: Option<ColumnTone>) -> Option<CellTone> {
    let (Some(tone), Cell::Num(n)) = (tone, value) else {
        return None;
    };
    if *n == 0.0 {
        return None;
    }
    let up = *n > 0.0;
    Some(if up == (tone == ColumnTone::HigherIsBetter) {
        CellTone::Good
    } else {
        CellTone::Bad
    })
}

/// Quote-aware CSV parser (`parseCsv`): `""` escapes, CRLF/LF, quoted
/// newlines kept, completely blank lines skipped.
pub fn parse_csv(input: &str, max_rows: usize) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut it = input.chars().peekable();
    while let Some(ch) = it.next() {
        if in_quotes {
            if ch == '"' {
                if it.peek() == Some(&'"') {
                    field.push('"');
                    it.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                if ch == '\r' && it.peek() == Some(&'\n') {
                    it.next();
                }
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                    if rows.len() >= max_rows {
                        return rows;
                    }
                }
                row.clear();
            }
            _ => field.push(ch),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if !(row.len() == 1 && row[0].is_empty()) {
            rows.push(row);
        }
    }
    rows
}

/// Rows `parse_csv` would return without a cap (`countCsvRows`).
pub fn count_csv_rows(input: &str) -> usize {
    if input.is_empty() {
        return 0;
    }
    let (mut count, mut in_quotes, mut content, mut comma) = (0, false, false, false);
    let mut it = input.chars().peekable();
    let mut finish = |content: &mut bool, comma: &mut bool| {
        if *content || *comma {
            count += 1;
        }
        *content = false;
        *comma = false;
    };
    while let Some(ch) = it.next() {
        if in_quotes {
            if ch == '"' && it.peek() == Some(&'"') {
                it.next();
            } else if ch == '"' {
                in_quotes = false;
            }
            content = true;
            continue;
        }
        match ch {
            '"' => {
                in_quotes = true;
                content = true;
            }
            ',' => comma = true,
            '\n' => finish(&mut content, &mut comma),
            '\r' => {
                finish(&mut content, &mut comma);
                if it.peek() == Some(&'\n') {
                    it.next();
                }
            }
            _ => content = true,
        }
    }
    finish(&mut content, &mut comma);
    count
}

fn coerce(text: &str) -> Cell {
    let t = text.trim();
    if t.is_empty() {
        return Cell::Null;
    }
    if is_numeric_text(t)
        && let Ok(n) = t.parse::<f64>()
        && n.is_finite()
    {
        return Cell::Num(n);
    }
    Cell::Str(text.to_string())
}

/// `/^[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?$/i`.
fn is_numeric_text(t: &str) -> bool {
    let b = t.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'-' | b'+')) {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if int_digits == 0 && i == frac_start {
            return false;
        }
    } else if int_digits == 0 {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if matches!(b.get(i), Some(b'-' | b'+')) {
            i += 1;
        }
        let exp_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == b.len()
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceRows {
    pub rows: Vec<Vec<Cell>>,
    /// Rows the file holds, when more than were kept.
    pub total: usize,
    pub file_truncated: bool,
}

/// Rows from a workspace file: a CSV with a header row (matched to columns
/// by key, then by label) or a JSON array of objects.
pub fn rows_from_source(
    path: &str,
    text: &str,
    columns: &[TableColumn],
    file_truncated: bool,
) -> Result<SourceRows, String> {
    let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lower = path.to_ascii_lowercase();
    let is_json = lower.ends_with(".json")
        || (!lower.ends_with(".csv") && clean.trim_start().starts_with('['));
    if is_json {
        if file_truncated {
            return Err(format!(
                "{path} is too large to read whole; use a CSV file for big tables"
            ));
        }
        let data: Value =
            serde_json::from_str(clean).map_err(|e| format!("{path} is not valid JSON: {e}"))?;
        let Some(list) = data.as_array() else {
            return Err(format!("{path} must hold a JSON list of rows"));
        };
        let mut rows = Vec::new();
        for (i, raw) in list.iter().take(SOURCE_ROW_LIMIT).enumerate() {
            let Some(o) = raw.as_object() else {
                return Err(format!("{path}[{i}] is not an object, expected an object"));
            };
            let mut row = Vec::with_capacity(columns.len());
            for c in columns {
                match o.get(&c.key) {
                    None | Some(Value::Null | Value::String(_) | Value::Bool(_)) => {}
                    Some(Value::Number(n)) if n.as_f64().is_some_and(f64::is_finite) => {}
                    Some(_) => {
                        return Err(format!(
                            "{path}[{i}].{} is not a cell, expected text, a number, true/false or null",
                            c.key
                        ));
                    }
                }
                row.push(Cell::from_json(o.get(&c.key)));
            }
            rows.push(row);
        }
        return Ok(SourceRows {
            rows,
            total: list.len(),
            file_truncated,
        });
    }
    let grid = parse_csv(clean, SOURCE_ROW_LIMIT + 1);
    if grid.is_empty() {
        return Ok(SourceRows {
            rows: Vec::new(),
            total: 0,
            file_truncated,
        });
    }
    let header: Vec<&str> = grid[0].iter().map(|h| h.trim()).collect();
    let index_for = |c: &TableColumn| {
        header
            .iter()
            .position(|h| *h == c.key)
            .or_else(|| header.iter().position(|h| *h == c.label))
    };
    let missing: Vec<&str> = columns
        .iter()
        .filter(|c| index_for(c).is_none())
        .map(|c| c.key.as_str())
        .collect();
    if missing.len() == columns.len() {
        return Err(format!(
            "{path} has no column named {}",
            missing
                .iter()
                .map(|k| format!("\"{k}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let dropped_partial = file_truncated && grid.len() <= SOURCE_ROW_LIMIT;
    let data = if dropped_partial {
        if grid.len() >= 2 {
            &grid[1..grid.len() - 1]
        } else {
            &[]
        }
    } else {
        &grid[1..]
    };
    let idx: Vec<Option<usize>> = columns.iter().map(index_for).collect();
    let rows: Vec<Vec<Cell>> = data
        .iter()
        .take(SOURCE_ROW_LIMIT)
        .map(|cells| {
            idx.iter()
                .map(|i| match i {
                    Some(i) => coerce(cells.get(*i).map_or("", String::as_str)),
                    None => Cell::Null,
                })
                .collect()
        })
        .collect();
    let total = if dropped_partial {
        rows.len()
    } else {
        rows.len().max(count_csv_rows(clean).saturating_sub(1))
    };
    Ok(SourceRows {
        rows,
        total,
        file_truncated,
    })
}
