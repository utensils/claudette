//! Rich block tests: the shared schema fixtures, parse rules, formatting,
//! geometry, table data, the loader's path rules and headless drawing.

use std::sync::Arc;

use claudette::documents::blocks::BlockKind;
use egui::{Rect, pos2, vec2};
use serde_json::{Value, json};

use super::format::*;
use super::geometry::*;
use super::loader;
use super::parse::{ParseResult, parse_rich_block};
use super::spec::*;
use super::table_data::*;
use super::{BlockHost, BlockIntent, document_block, fence, fence_kind, take_intents, with_host};
use crate::theme::ThemeTokens;

mod language;

// ---------------------------------------------------------------- fixtures

const FIXTURES: [(&str, &str); 11] = [
    (
        "annotate",
        include_str!("../../../../src/tests/fixtures/blocks/annotate.json"),
    ),
    (
        "callout",
        include_str!("../../../../src/tests/fixtures/blocks/callout.json"),
    ),
    (
        "chart",
        include_str!("../../../../src/tests/fixtures/blocks/chart.json"),
    ),
    (
        "choice",
        include_str!("../../../../src/tests/fixtures/blocks/choice.json"),
    ),
    (
        "code",
        include_str!("../../../../src/tests/fixtures/blocks/code.json"),
    ),
    (
        "compare",
        include_str!("../../../../src/tests/fixtures/blocks/compare.json"),
    ),
    (
        "decision",
        include_str!("../../../../src/tests/fixtures/blocks/decision.json"),
    ),
    (
        "metrics",
        include_str!("../../../../src/tests/fixtures/blocks/metrics.json"),
    ),
    (
        "plan",
        include_str!("../../../../src/tests/fixtures/blocks/plan.json"),
    ),
    (
        "status",
        include_str!("../../../../src/tests/fixtures/blocks/status.json"),
    ),
    (
        "table",
        include_str!("../../../../src/tests/fixtures/blocks/table.json"),
    ),
];

#[test]
fn shared_fixtures_parse_like_the_kit() {
    let mut checked = 0;
    for (name, raw) in FIXTURES {
        let kind = BlockKind::from_name(name).expect(name);
        let fx: Value = serde_json::from_str(raw).expect(name);
        for (i, v) in fx["valid"].as_array().into_iter().flatten().enumerate() {
            let r = parse_rich_block(kind, &v.to_string(), false);
            assert!(matches!(r, ParseResult::Ok(_)), "{name} valid[{i}]: {r:?}");
            checked += 1;
        }
        for (i, c) in fx["invalid"].as_array().into_iter().flatten().enumerate() {
            let want = c["field"].as_str().unwrap_or("");
            match parse_rich_block(kind, &c["json"].to_string(), false) {
                ParseResult::Error { field, .. } => {
                    assert_eq!(field, want, "{name} invalid[{i}]")
                }
                // `code` / `plan` that are not block objects are plain code
                // (D16); the kit then reports no field.
                ParseResult::NotABlock => {
                    assert!(
                        matches!(kind, BlockKind::Code | BlockKind::Plan),
                        "{name} invalid[{i}]"
                    )
                }
                ParseResult::Ok(_) => panic!("{name} invalid[{i}] parsed"),
            }
            checked += 1;
        }
    }
    assert!(checked > 50, "only {checked} fixture cases");
}

#[test]
fn every_kind_is_a_fence_tag() {
    for k in BlockKind::ALL {
        assert_eq!(fence_kind(k.name()), Some(k));
    }
    assert_eq!(fence_kind("chart extra words"), Some(BlockKind::Chart));
    assert_eq!(fence_kind("claudette-chart"), None);
    assert_eq!(fence_kind("rust"), None);
    assert_eq!(fence_kind(""), None);
}

// ------------------------------------------------------------- parse rules

fn ok(kind: BlockKind, src: &str) -> RichSpec {
    match parse_rich_block(kind, src, true) {
        ParseResult::Ok(s) => s,
        other => panic!("{src}: {other:?}"),
    }
}

#[test]
fn new_kinds_with_a_non_json_body_are_plain_code() {
    for k in [
        BlockKind::Callout,
        BlockKind::Choice,
        BlockKind::Decision,
        BlockKind::Plan,
        BlockKind::Compare,
        BlockKind::Annotate,
        BlockKind::Code,
    ] {
        assert_eq!(
            parse_rich_block(k, "fn main() {}", true),
            ParseResult::NotABlock,
            "{k:?}"
        );
    }
}

#[test]
fn original_kinds_keep_their_error_card() {
    for k in [
        BlockKind::Metrics,
        BlockKind::Chart,
        BlockKind::Table,
        BlockKind::Status,
    ] {
        match parse_rich_block(k, "not json at all", true) {
            ParseResult::Error { error, field } => {
                assert!(error.starts_with("Not valid JSON"), "{error}");
                assert_eq!(field, "");
            }
            other => panic!("{k:?}: {other:?}"),
        }
    }
}

#[test]
fn never_code_kinds_that_open_like_an_object_are_errors() {
    for k in [
        BlockKind::Callout,
        BlockKind::Choice,
        BlockKind::Decision,
        BlockKind::Compare,
        BlockKind::Annotate,
    ] {
        assert!(matches!(
            parse_rich_block(k, "{ broken: ", false),
            ParseResult::Error { .. }
        ));
    }
    // Plan and code are tagged on real code: an object-like body that is
    // not JSON stays code.
    assert_eq!(
        parse_rich_block(BlockKind::Plan, "{ broken", false),
        ParseResult::NotABlock
    );
    assert_eq!(
        parse_rich_block(BlockKind::Code, "{ let x = 1; }", false),
        ParseResult::NotABlock
    );
}

#[test]
fn code_and_plan_need_their_key_to_be_blocks() {
    assert_eq!(
        parse_rich_block(BlockKind::Code, r#"{"lines":[1,2]}"#, true),
        ParseResult::NotABlock
    );
    assert_eq!(
        parse_rich_block(BlockKind::Plan, r#"{"caption":"x","unit":"day"}"#, true),
        ParseResult::NotABlock
    );
    assert_eq!(
        parse_rich_block(BlockKind::Code, "[1,2]", true),
        ParseResult::NotABlock
    );
}

#[test]
fn repair_runs_only_when_not_streaming() {
    let broken = r#"{"items":[{"label":"Cost","value":"$4"},"#;
    assert!(matches!(
        parse_rich_block(BlockKind::Metrics, broken, true),
        ParseResult::Ok(_)
    ));
    assert!(matches!(
        parse_rich_block(BlockKind::Metrics, broken, false),
        ParseResult::Error { .. }
    ));
    // The egui extensions: single quotes and raw newlines.
    let quoted = "{'kind':'note','text':'two\nlines'}";
    match parse_rich_block(BlockKind::Callout, quoted, true) {
        ParseResult::Ok(RichSpec::Callout(c)) => assert_eq!(c.text, "two\nlines"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn schema_errors_name_the_field() {
    match parse_rich_block(
        BlockKind::Chart,
        r#"{"type":"pie","x":["a"],"series":[]}"#,
        true,
    ) {
        ParseResult::Error { error, field } => {
            assert_eq!(field, "type");
            assert!(error.starts_with("type "), "{error}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn specs_are_built_from_validated_json() {
    let RichSpec::Metrics(m) = ok(
        BlockKind::Metrics,
        r#"{"caption":"Week","tiles":[{"label":"Cost","value":4.5,"delta":"-3%","tone":"better","series":[1,2,3]}],"source":"billing","as_of":"Mon"}"#,
    ) else {
        panic!()
    };
    assert_eq!(m.caption.as_deref(), Some("Week"));
    assert_eq!(m.items[0].value, "4.5");
    assert_eq!(m.items[0].tone, Tone::Better);
    assert_eq!(m.items[0].series.as_deref(), Some(&[1.0, 2.0, 3.0][..]));
    assert_eq!(m.source.as_deref(), Some("billing"));
    // A bare list is the items.
    let RichSpec::Metrics(m) = ok(BlockKind::Metrics, r#"[{"label":"A","value":"1"}]"#) else {
        panic!()
    };
    assert_eq!(m.items.len(), 1);
    assert_eq!(m.items[0].tone, Tone::Neutral);

    let RichSpec::Chart(c) = ok(
        BlockKind::Chart,
        r#"{"type":"line","x":["a","b",3],"series":[{"name":"s","values":[1,2,3],"unit":"ms"}],"highlight":{"x":3,"label":"peak"}}"#,
    ) else {
        panic!()
    };
    assert_eq!(c.ty, ChartType::Line);
    assert_eq!(c.x, ["a", "b", "3"]);
    assert_eq!(c.highlight, Some((2, Some("peak".into()))));

    let RichSpec::Table(tb) = ok(
        BlockKind::Table,
        r#"{"columns":[{"key":"n","label":"Name"},{"key":"d","tone":"lower-is-better","align":"right"}],"rows":[{"n":"a","d":-1},{"n":"b"}],"sort":{"key":"d","dir":"desc"},"limit":1,"source":{"label":"ci"}}"#,
    ) else {
        panic!()
    };
    assert_eq!(tb.columns[1].tone, Some(ColumnTone::LowerIsBetter));
    assert_eq!(tb.columns[1].label, "d");
    assert_eq!(tb.rows.as_ref().unwrap()[1][1], Cell::Null);
    assert_eq!(
        tb.sort,
        Some(TableSort {
            key: "d".into(),
            dir: SortDir::Desc
        })
    );
    assert_eq!(tb.limit, Some(1));
    assert_eq!(tb.source_label.as_deref(), Some("ci"));
    let RichSpec::Table(tb) = ok(
        BlockKind::Table,
        r#"{"columns":[{"key":"a"}],"source":" data/x.csv "}"#,
    ) else {
        panic!()
    };
    assert_eq!(tb.source.as_deref(), Some("data/x.csv"));
    assert!(tb.rows.is_none());

    let RichSpec::Status(s) = ok(
        BlockKind::Status,
        r#"{"caption":"CI","items":[{"name":"lint","state":" PASSED ","meta":12}]}"#,
    ) else {
        panic!()
    };
    assert_eq!(s.items[0].state, "passed");
    assert_eq!(s.items[0].meta.as_deref(), Some("12"));

    let RichSpec::Plan(p) = ok(
        BlockKind::Plan,
        r#"{"caption":"Ship","unit":"day","steps":[{"name":"a","start":"Wed","days":2,"visible":true},{"name":"b","start":0,"days":1}]}"#,
    ) else {
        panic!()
    };
    assert_eq!(p.steps[0].start, PlanStart::Weekday(2));
    assert!(p.steps[0].visible);

    let RichSpec::Code(c) = ok(
        BlockKind::Code,
        r#"{"path":"src/lib.rs","commit":"abcdef1","lines":[3,9],"highlight":[4,5],"diff":{"from":"1234567"}}"#,
    ) else {
        panic!()
    };
    assert_eq!((c.from, c.to, c.highlight), (3, 9, Some((4, 5))));
    assert_eq!(c.diff_from.as_deref(), Some("1234567"));

    let RichSpec::Compare(c) = ok(
        BlockKind::Compare,
        r#"{"before":"a.png","after":"b.PNG","labels":["Old","New"],"mode":"slider"}"#,
    ) else {
        panic!()
    };
    assert!(c.image);
    assert_eq!(c.mode, CompareMode::Slider);
    assert_eq!(c.labels, Some(["Old".to_string(), "New".to_string()]));
}

#[test]
fn status_aliases_match_status_state_ts() {
    for (s, c) in [
        ("passed", StatusCanon::Done),
        ("ok", StatusCanon::Done),
        ("errored", StatusCanon::Failed),
        ("in-progress", StatusCanon::Running),
        ("pending", StatusCanon::Queued),
        ("blocked", StatusCanon::NeedsYou),
        ("canceled", StatusCanon::Skipped),
    ] {
        assert_eq!(StatusCanon::of(s), Some(c), "{s}");
    }
    assert_eq!(StatusCanon::of("mystery"), None);
    assert_eq!(StatusCanon::Failed.label(), "Failed");
}

// ------------------------------------------------------------------ format

#[test]
fn format_number_matches_intl() {
    assert_eq!(format_number(0.0), "0");
    assert_eq!(format_number(-0.0), "0");
    assert_eq!(format_number(1234567.891), "1,234,567.89");
    assert_eq!(format_number(-3.5), "\u{2212}3.5");
    assert_eq!(format_number(12.0), "12");
    assert_eq!(format_number(0.004567), "0.00457");
    assert_eq!(format_number(-0.004), "\u{2212}0.004");
    assert_eq!(format_number(0.1 + 0.2), "0.3");
    assert_eq!(format_number(999.999), "1,000");
}

#[test]
fn units_and_signs() {
    assert_eq!(with_unit("41.2", Some("s")), "41.2s");
    assert_eq!(with_unit("8.7", Some("min")), "8.7 min");
    assert_eq!(with_unit("1", None), "1");
    assert_eq!(format_signed(0.4), "+0.4");
    assert_eq!(format_signed(-0.3), "\u{2212}0.3");
    assert_eq!(format_signed(0.0), "0");
    assert_eq!(format_signed(0.001), "+0.001");
}

#[test]
fn js_number_strings() {
    assert_eq!(js_number(120.0), "120");
    assert_eq!(js_number(1.5), "1.5");
    assert_eq!(js_number(-2.0), "-2");
    assert_eq!(js_number(1e21), "1e+21");
    assert_eq!(js_number(1.5e-8), "1.5e-8");
}

#[test]
fn copy_texts() {
    let RichSpec::Chart(c) = ok(
        BlockKind::Chart,
        r#"{"type":"bar","x":["Mon","Tue"],"series":[{"name":"p50","values":[1,2],"unit":"ms"},{"name":"p99, slow","values":[3,4]}]}"#,
    ) else {
        panic!()
    };
    assert_eq!(chart_csv(&c), "x,p50 (ms),\"p99, slow\"\nMon,1,3\nTue,2,4");
    let RichSpec::Metrics(m) = ok(
        BlockKind::Metrics,
        r#"[{"label":"Cost","value":"$4","delta":"+1"},{"label":"Runs","value":3}]"#,
    ) else {
        panic!()
    };
    assert_eq!(metrics_markdown(&m), "- Cost: $4 (+1)\n- Runs: 3");
    let RichSpec::Status(s) = ok(
        BlockKind::Status,
        r#"[{"name":"lint","state":"done","meta":"2s"},{"name":"test","state":"failed"}]"#,
    ) else {
        panic!()
    };
    assert_eq!(status_markdown(&s), "- lint: done · 2s\n- test: failed");
    let RichSpec::Decision(d) = ok(
        BlockKind::Decision,
        r#"{"decided":"Use SQLite","because":"Local","rejected":["Postgres","Files"],"revisit_if":"Sync"}"#,
    ) else {
        panic!()
    };
    assert_eq!(
        decision_markdown(&d),
        "- Decided: Use SQLite\n- Because: Local\n- Rejected: Postgres; Files\n- Revisit if: Sync"
    );
    let RichSpec::Choice(ch) = ok(
        BlockKind::Choice,
        r#"{"caption":"Cache","criteria":["Speed"],"options":[{"id":"a","name":"Redis","cells":["fast|er"]},{"id":"b","name":"None","cells":["slow"]}]}"#,
    ) else {
        panic!()
    };
    assert_eq!(
        choice_markdown(&ch),
        "|  | a · Redis | b · None |\n| --- | --- | --- |\n| Speed | fast\\|er | slow |"
    );
}

// ---------------------------------------------------------------- geometry

#[test]
fn nice_scale_includes_zero_and_rounds_out() {
    let s = nice_scale(&[3.0, 47.0], 3);
    assert_eq!((s.min, s.max), (0.0, 50.0));
    assert_eq!(s.ticks, [0.0, 25.0, 50.0]);
    let s = nice_scale(&[-12.0, 8.0], 3);
    assert_eq!((s.min, s.max), (-20.0, 10.0));
    assert_eq!(s.ticks, [-20.0, -10.0, 0.0, 10.0]);
    let s = nice_scale(&[0.1, 0.3], 3);
    assert_eq!(s.ticks, [0.0, 0.2, 0.4]);
    let s = nice_scale(&[0.0], 3);
    assert_eq!((s.min, s.max), (0.0, 1.0));
}

#[test]
fn x_labels_thin_from_the_last() {
    let labels: Vec<String> = (0..10).map(|i| format!("d{i}")).collect();
    assert_eq!(
        visible_label_indices(&labels, 10_000.0),
        (0..10).collect::<Vec<_>>()
    );
    // slot = 2*7+12 = 26px; 100px fits 3 → step 4 from the end.
    assert_eq!(visible_label_indices(&labels, 100.0), [1, 5, 9]);
    assert!(visible_label_indices(&[], 100.0).is_empty());
}

#[test]
fn pointer_slots() {
    assert_eq!(slot_at(0.0, 100.0, 4, ChartType::Bar), 0);
    assert_eq!(slot_at(99.0, 100.0, 4, ChartType::Bar), 3);
    assert_eq!(slot_at(100.0, 100.0, 4, ChartType::Bar), 3);
    assert_eq!(slot_at(40.0, 100.0, 4, ChartType::Line), 1);
    assert_eq!(slot_at(60.0, 100.0, 4, ChartType::Line), 2);
    assert_eq!(slot_at(50.0, 100.0, 1, ChartType::Line), 0);
}

fn plan(json: &str) -> PlanSpec {
    match ok(BlockKind::Plan, json) {
        RichSpec::Plan(p) => p,
        _ => unreachable!(),
    }
}

#[test]
fn plan_layout_offsets_weekdays_and_weeks() {
    let p = plan(
        r#"{"caption":"c","unit":"day","steps":[{"name":"a","start":0,"days":2},{"name":"b","start":3,"days":4}]}"#,
    );
    // Wednesday, noon.
    let l = plan_layout(&p, 2, 0.5);
    assert_eq!(l.columns, 7);
    assert_eq!(l.column_ids, [2, 3, 4, 5, 6, 0, 1]);
    assert_eq!(
        l.bars[1],
        PlanBar {
            start_col: 3,
            span: 4
        }
    );
    assert!((l.today - 0.5 / 7.0).abs() < 1e-9);
    assert!(!l.weekday_axis);

    let p = plan(
        r#"{"caption":"c","unit":"day","steps":[{"name":"a","start":"Mon","days":1},{"name":"b","start":1,"days":1}]}"#,
    );
    let l = plan_layout(&p, 2, 0.0);
    assert!(l.weekday_axis);
    assert_eq!(l.column_ids[0], 0);
    // An offset counts from today on a weekday axis.
    assert_eq!(l.bars[1].start_col, 3);
    assert_eq!(l.columns, 5);

    let p = plan(r#"{"caption":"c","unit":"week","steps":[{"name":"a","start":1,"weeks":2}]}"#);
    let l = plan_layout(&p, 0, 0.0);
    assert_eq!(l.columns, 4);
    assert_eq!(
        l.bars[0],
        PlanBar {
            start_col: 1,
            span: 2
        }
    );
    assert_eq!(l.today, 0.0);
}

// -------------------------------------------------------------- table data

fn cols(keys: &[&str]) -> Vec<TableColumn> {
    keys.iter().map(|k| TableColumn::plain(k, k)).collect()
}

#[test]
fn sorting_is_stable_with_empties_last() {
    let rows = vec![
        vec![Cell::Str("b".into()), Cell::Num(2.0)],
        vec![Cell::Str("a".into()), Cell::Null],
        vec![Cell::Str("c".into()), Cell::Num(2.0)],
        vec![Cell::Str("".into()), Cell::Num(1.0)],
    ];
    let c = cols(&["n", "v"]);
    let asc = TableSort {
        key: "v".into(),
        dir: SortDir::Asc,
    };
    assert_eq!(sort_rows(&rows, &c, Some(&asc)), [3, 0, 2, 1]);
    let desc = TableSort {
        key: "v".into(),
        dir: SortDir::Desc,
    };
    assert_eq!(sort_rows(&rows, &c, Some(&desc)), [0, 2, 3, 1]);
    let by_name = TableSort {
        key: "n".into(),
        dir: SortDir::Asc,
    };
    assert_eq!(sort_rows(&rows, &c, Some(&by_name)), [1, 0, 2, 3]);
    assert_eq!(sort_rows(&rows, &c, None), [0, 1, 2, 3]);
}

#[test]
fn natural_order_compares_digit_runs() {
    use std::cmp::Ordering;
    assert_eq!(natural_cmp("item2", "item10"), Ordering::Less);
    assert_eq!(natural_cmp("B", "a"), Ordering::Greater);
    assert_eq!(natural_cmp("a", "A"), Ordering::Less);
    assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
}

#[test]
fn next_sort_flips_or_starts_by_type() {
    let s = next_sort(None, "n", true);
    assert_eq!(s.dir, SortDir::Desc);
    assert_eq!(next_sort(None, "t", false).dir, SortDir::Asc);
    assert_eq!(next_sort(Some(&s), "n", true).dir, SortDir::Asc);
    assert_eq!(next_sort(Some(&s), "t", false).key, "t");
}

#[test]
fn csv_cell_tone_and_numeric_columns() {
    let c = vec![
        TableColumn {
            unit: Some("ms".into()),
            ..TableColumn::plain("a", "Lat")
        },
        TableColumn::plain("b", "Note"),
    ];
    let rows = [
        vec![Cell::Num(1.5), Cell::Str("say \"hi\", ok".into())],
        vec![Cell::Null, Cell::Bool(true)],
    ];
    let refs: Vec<&Vec<Cell>> = rows.iter().collect();
    assert_eq!(
        to_csv(&c, &refs),
        "Lat (ms),Note\n1.5,\"say \"\"hi\"\", ok\"\n,true"
    );
    assert_eq!(
        cell_tone(&Cell::Num(2.0), Some(ColumnTone::HigherIsBetter)),
        Some(CellTone::Good)
    );
    assert_eq!(
        cell_tone(&Cell::Num(2.0), Some(ColumnTone::LowerIsBetter)),
        Some(CellTone::Bad)
    );
    assert_eq!(
        cell_tone(&Cell::Num(0.0), Some(ColumnTone::LowerIsBetter)),
        None
    );
    assert_eq!(
        cell_tone(&Cell::Str("1".into()), Some(ColumnTone::LowerIsBetter)),
        None
    );
    assert!(is_numeric_column(&rows, 0));
    assert!(!is_numeric_column(&rows, 1));
}

#[test]
fn csv_parsing_follows_csv_ts() {
    let g = parse_csv(
        "a,b\r\n\"x, y\",\"he said \"\"hi\"\"\"\n\n1,\"multi\nline\"\n",
        100,
    );
    assert_eq!(g.len(), 3);
    assert_eq!(g[1], ["x, y", "he said \"hi\""]);
    assert_eq!(g[2], ["1", "multi\nline"]);
    assert_eq!(count_csv_rows("a,b\n\n1,\"x\ny\"\n2,3"), 3);
    assert_eq!(parse_csv("a\nb\nc\n", 2).len(), 2);
}

#[test]
fn rows_from_csv_and_json_sources() {
    let c = vec![
        TableColumn::plain("day", "Day"),
        TableColumn::plain("p50", "Median"),
    ];
    let r = rows_from_source(
        "lat.csv",
        "\u{feff}day,Median\nMon,120\nTue, 1e2 \nWed,\n",
        &c,
        false,
    )
    .unwrap();
    assert_eq!(r.rows.len(), 3);
    assert_eq!(r.rows[0], [Cell::Str("Mon".into()), Cell::Num(120.0)]);
    assert_eq!(r.rows[1][1], Cell::Num(100.0));
    assert_eq!(r.rows[2][1], Cell::Null);
    assert_eq!(r.total, 3);
    let err = rows_from_source("x.csv", "q,r\n1,2", &c, false).unwrap_err();
    assert!(
        err.contains("has no column named \"day\", \"p50\""),
        "{err}"
    );
    // A cut-short file drops its last, possibly partial, row.
    let r = rows_from_source("lat.csv", "day,p50\nMon,1\nTu", &c, true).unwrap();
    assert_eq!(r.rows.len(), 1);
    assert!(r.file_truncated);

    let r = rows_from_source(
        "rows.json",
        r#"[{"day":"Mon","p50":3},{"day":"Tue"}]"#,
        &c,
        false,
    )
    .unwrap();
    assert_eq!(r.rows[1], [Cell::Str("Tue".into()), Cell::Null]);
    assert!(rows_from_source("rows.json", r#"{"a":1}"#, &c, false).is_err());
    assert!(rows_from_source("rows.json", r#"[{"day":[1]}]"#, &c, false).is_err());
    assert!(
        rows_from_source("rows.json", "[]", &c, true)
            .unwrap_err()
            .to_string()
            .contains("too large")
    );
    // Without an extension, a body that opens with `[` is JSON.
    assert!(rows_from_source("rows", r#"[{"day":"x"}]"#, &c, false).is_ok());
}

// ------------------------------------------------------------------ loader

#[test]
fn resolve_refuses_paths_outside_the_worktree() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.txt"), "hello").unwrap();
    assert!(loader::resolve(dir.path(), "src/a.txt").is_ok());
    assert!(
        loader::resolve(dir.path(), "../etc/passwd")
            .unwrap_err()
            .to_string()
            .contains("leaves the workspace")
    );
    assert!(
        loader::resolve(dir.path(), "/etc/passwd")
            .unwrap_err()
            .to_string()
            .contains("absolute")
    );
    assert!(
        loader::resolve(dir.path(), "https://x.test/a")
            .unwrap_err()
            .to_string()
            .contains("URL")
    );
    assert!(loader::resolve(dir.path(), "missing.txt").is_err());
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), dir.path().join("link")).unwrap();
        assert!(
            loader::resolve(dir.path(), "link")
                .unwrap_err()
                .to_string()
                .contains("leaves the workspace")
        );
    }
}

#[test]
fn read_text_flags_binary_and_reads_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("t.csv"), "a,b\n1,2\n").unwrap();
    std::fs::write(dir.path().join("b.bin"), [0u8, 159, 146, 150]).unwrap();
    let t = loader::read_text(dir.path(), "t.csv").unwrap();
    assert_eq!(t.content.as_deref(), Some("a,b\n1,2\n"));
    assert!(!t.is_binary && !t.truncated);
    assert!(loader::read_text(dir.path(), "b.bin").unwrap().is_binary);
}

fn png_bytes(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&vec![200u8; (w * h * 3) as usize])
            .unwrap();
    }
    out
}

fn base64_encode(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[test]
fn base64_png_and_data_urls() {
    assert_eq!(loader::base64_decode("aGVsbG8=").unwrap(), b"hello");
    assert_eq!(loader::base64_decode("aGVs\nbG8").unwrap(), b"hello");
    assert!(loader::base64_decode("a$b").is_none());
    let png = png_bytes(3, 2);
    let url = format!("data:image/png;base64,{}", base64_encode(&png));
    let bytes = loader::data_url_bytes(&url).unwrap();
    assert_eq!(bytes, png);
    let img = loader::decode_png(&bytes).unwrap();
    assert_eq!([img.width(), img.height()], [3, 2]);
    assert!(loader::decode_png(b"GIF89a").is_err());
    assert!(loader::data_url_bytes("data:text/plain,hi").is_none());
}

// --------------------------------------------------------------- headless

struct Harness {
    ctx: egui::Context,
    tokens: Arc<ThemeTokens>,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let tokens = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
        Self {
            ctx,
            tokens,
            time: 0.0,
        }
    }

    fn frame<R>(&mut self, width: f32, mut f: impl FnMut(&mut egui::Ui, &ThemeTokens) -> R) -> R {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 4000.0))),
            time: Some(self.time),
            ..Default::default()
        };
        let t = self.tokens.clone();
        let mut out = None;
        let mut full = self.ctx.run_ui(input, |ui| out = Some(f(ui, &t)));
        full.textures_delta.clear();
        out.expect("frame ran")
    }
}

fn host() -> BlockHost {
    BlockHost {
        enabled: true,
        chat_session_id: Some("cs".into()),
        workspace_id: Some("w".into()),
        ..BlockHost::default()
    }
}

const SAMPLES: [(&str, &str); 11] = [
    (
        "metrics",
        r#"{"tiles":[{"label":"Cost","value":"$4.20","delta":"-8%","tone":"better","series":[3,4,2,5]},{"label":"Runs","value":12},{"label":"p95","value":"41s","delta":"+2s","tone":"worse"}],"source":"usage","as_of":"today"}"#,
    ),
    (
        "chart",
        r#"{"type":"bar","x":["Mon","Tue","Wed"],"series":[{"name":"p50","values":[1,-2,3],"unit":"s"},{"name":"p99","values":[2,3,4],"unit":"s"}],"highlight":{"x":"Wed","label":"slow"}}"#,
    ),
    (
        "table",
        r#"{"columns":[{"key":"n","label":"Name"},{"key":"d","label":"Δ","tone":"higher-is-better"}],"rows":[{"n":"a","d":1},{"n":"b","d":-2},{"n":"c"}],"limit":2}"#,
    ),
    (
        "status",
        r#"[{"name":"lint","state":"done","meta":"2s"},{"name":"test","state":"running"},{"name":"x","state":"???"}]"#,
    ),
    (
        "callout",
        r#"{"kind":"risk","text":"This drops the cache.","by":"agent"}"#,
    ),
    (
        "choice",
        r#"{"caption":"Cache","criteria":["Speed","Cost"],"options":[{"id":"a","name":"Redis","cells":["fast","$$"],"recommended":true},{"id":"b","name":"None","cells":["slow","free"]}]}"#,
    ),
    (
        "decision",
        r#"{"decided":"Use SQLite","because":"Local first","rejected":["Postgres"],"revisit_if":"We sync","supersedes":"old-doc"}"#,
    ),
    (
        "plan",
        r#"{"caption":"Ship","unit":"week","steps":[{"name":"Build","start":0,"weeks":2},{"name":"Launch","start":2,"weeks":1,"visible":true}]}"#,
    ),
    ("compare", r#"{"before":"a.txt","after":"b.txt"}"#),
    (
        "annotate",
        r#"{"image":"shot.png","pins":[{"x":10,"y":20,"text":"Here"}]}"#,
    ),
    ("code", r#"{"path":"src/lib.rs","lines":[1,3]}"#),
];

#[test]
fn a_recommended_option_keeps_its_name_whole_in_a_narrow_table() {
    let h = Harness::new();
    let src = r#"{"caption":"Cache","criteria":["Speed"],"options":[{"id":"a","name":"Redis","cells":["1"],"recommended":true},{"id":"b","name":"Memcached","cells":["2"]},{"id":"c","name":"In-process LRU","cells":["3"]}]}"#;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(560.0, 800.0))),
        ..Default::default()
    };
    let mut out = h.ctx.run_ui(input, |ui| {
        with_host(&ui.ctx().clone(), host(), || {
            assert!(fence(ui, &h.tokens, "choice", src, 0));
        });
    });
    out.textures_delta.clear();
    let texts: Vec<_> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t),
            _ => None,
        })
        .collect();
    let find = |s: &str| *texts.iter().find(|t| t.galley.text() == s).expect(s);
    let (name, badge) = (find("a · Redis"), find("Recommended"));
    assert_eq!(name.galley.rows.len(), 1);
    assert!(
        !name
            .visual_bounding_rect()
            .intersects(badge.visual_bounding_rect())
    );
}

#[test]
fn every_kind_draws_headlessly_at_wide_and_narrow_widths() {
    let mut h = Harness::new();
    for width in [900.0, 360.0] {
        for _ in 0..3 {
            h.frame(width, |ui, t| {
                with_host(&ui.ctx().clone(), host(), || {
                    for (i, (lang, src)) in SAMPLES.iter().enumerate() {
                        assert!(fence(ui, t, lang, src, i), "{lang} did not draw");
                    }
                    // Streaming: an unfinished body is a skeleton, not plain code.
                    let ctx = ui.ctx().clone();
                    with_host(
                        &ctx,
                        BlockHost {
                            streaming: true,
                            ..host()
                        },
                        || {
                            assert!(fence(ui, t, "chart", r#"{"type":"bar","x":["a""#, "s"));
                        },
                    );
                    // Finished but broken: the error card.
                    assert!(fence(ui, t, "metrics", "{oops", "e"));
                });
            });
        }
    }
    // Drawing queued nothing.
    assert!(take_intents(&h.ctx).is_empty());
}

#[test]
fn fence_falls_back_without_a_host_or_when_off() {
    let mut h = Harness::new();
    h.frame(600.0, |ui, t| {
        assert!(!fence(ui, t, "metrics", SAMPLES[0].1, 0), "no host");
        let ctx = ui.ctx().clone();
        with_host(
            &ctx,
            BlockHost {
                enabled: false,
                ..host()
            },
            || {
                assert!(!fence(ui, t, "metrics", SAMPLES[0].1, 1), "disabled");
            },
        );
        with_host(&ctx, host(), || {
            assert!(!fence(ui, t, "rust", "fn main() {}", 2));
            assert!(!fence(ui, t, "code", "fn main() {}", 3), "plain code fence");
            assert!(fence(ui, t, "metrics", SAMPLES[0].1, 4));
        });
        assert!(super::current_host(&ctx).is_none(), "host popped");
    });
}

#[test]
fn hosts_nest_and_restore() {
    let ctx = egui::Context::default();
    assert!(super::current_host(&ctx).is_none());
    with_host(&ctx, host(), || {
        with_host(
            &ctx,
            BlockHost {
                streaming: true,
                ..host()
            },
            || {
                assert!(super::current_host(&ctx).unwrap().streaming);
            },
        );
        assert!(!super::current_host(&ctx).unwrap().streaming);
    });
    assert!(super::current_host(&ctx).is_none());
}

#[test]
fn intents_queue_only_from_interactive_uis() {
    let mut h = Harness::new();
    let intent = BlockIntent::Choose {
        chat_session_id: "cs".into(),
        document: None,
        option_id: "a".into(),
        option_name: "Redis".into(),
        caption: "Cache".into(),
    };
    h.frame(600.0, |ui, _| {
        super::host::push_intent(ui, intent.clone());
        let hidden = ui.new_child(egui::UiBuilder::new().invisible());
        super::host::push_intent(&hidden, intent.clone());
    });
    assert_eq!(take_intents(&h.ctx), [intent]);
    assert!(take_intents(&h.ctx).is_empty());
}

#[test]
fn file_blocks_read_from_the_worktree() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "one\ntwo").unwrap();
    std::fs::write(dir.path().join("b.txt"), "one\nthree").unwrap();
    std::fs::write(dir.path().join("rows.csv"), "n,d\nx,1\ny,2\n").unwrap();
    std::fs::write(dir.path().join("shot.png"), png_bytes(4, 4)).unwrap();
    let mut h = Harness::new();
    let worktree_host = BlockHost {
        worktree: Some(dir.path().to_path_buf()),
        ..host()
    };
    let table = r#"{"columns":[{"key":"n"},{"key":"d"}],"source":"rows.csv"}"#;
    for _ in 0..200 {
        h.frame(800.0, |ui, t| {
            with_host(&ui.ctx().clone(), worktree_host.clone(), || {
                assert!(fence(ui, t, "compare", SAMPLES[8].1, 0));
                assert!(fence(ui, t, "annotate", SAMPLES[9].1, 1));
                assert!(fence(ui, t, "table", table, 2));
            });
        });
        let ctx = h.ctx.clone();
        let done = [
            loader_state(&ctx, &format!("text\0{}\0a.txt", dir.path().display())),
            loader_state(&ctx, &format!("text\0{}\0b.txt", dir.path().display())),
            loader_state(&ctx, &format!("text\0{}\0rows.csv", dir.path().display())),
            loader_state(&ctx, &format!("img\0{}\0shot.png", dir.path().display())),
        ];
        if done.iter().all(|d| *d == Some(true)) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("workspace files never loaded");
}

/// `Some(true)` once the loader holds a finished (ready) entry for `key`.
fn loader_state(ctx: &egui::Context, key: &str) -> Option<bool> {
    loader::cached(ctx, key).map(|v| matches!(v, loader::Load::Ready(_)))
}

#[test]
fn document_blocks_draw_valid_invalid_and_unavailable() {
    let html = r#"<html><body>
        <cd-metrics data='[{"label":"Cost","value":"$4"}]'></cd-metrics>
        <cd-chart data='{"type":"pie"}'></cd-chart>
        <cd-callout kind="note">Plain words.</cd-callout>
        <cd-table></cd-table>
        <cd-code data='{"path":"src/lib.rs","lines":[3,4]}'></cd-code>
        <cd-compare data='{"before":"a.png","after":"b.png"}'></cd-compare>
    </body></html>"#;
    let ex = claudette::documents::blocks::extract(html);
    assert_eq!(ex.blocks.len(), 6);
    let png = format!("data:image/png;base64,{}", base64_encode(&png_bytes(2, 2)));
    let resources = json!({
        "files": {},
        "images": {"a.png": png, "b.png": png},
        "excerpts": [{
            "path": "src/lib.rs", "from": 3, "to": 4,
            "excerpt": {"commit": "abc1234def5678abc1234def5678abc1234def56",
                        "lines": [{"n": 3, "text": "fn main() {"}, {"n": 4, "text": "}"}],
                        "total_lines": 10, "exists_at_commit": true}
        }]
    });
    let mut h = Harness::new();
    for _ in 0..50 {
        h.frame(700.0, |ui, t| {
            for (i, b) in ex.blocks.iter().enumerate() {
                document_block(ui, t, b, Some(&resources), ("with", i));
                document_block(ui, t, b, None, ("without", i));
            }
        });
    }
    assert!(take_intents(&h.ctx).is_empty());
}
