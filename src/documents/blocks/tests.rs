use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/tests/fixtures/blocks")
}

fn fixture(kind: BlockKind) -> Value {
    let path = fixture_dir().join(format!("{}.json", kind.name()));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// D15: every shared case, for all eleven kinds. The frontend runs the same
/// files.
#[test]
fn shared_fixture_cases_agree() {
    let mut failures = Vec::new();
    for kind in BlockKind::ALL {
        let f = fixture(kind);
        let valid = f["valid"].as_array().expect("valid list");
        let invalid = f["invalid"].as_array().expect("invalid list");
        assert!(!valid.is_empty(), "{} has no valid cases", kind.name());
        assert!(!invalid.is_empty(), "{} has no invalid cases", kind.name());
        for (i, case) in valid.iter().enumerate() {
            if let Err(e) = validate(kind, case) {
                failures.push(format!("{} valid[{i}]: {e}", kind.name()));
            }
        }
        for (i, case) in invalid.iter().enumerate() {
            let field = case["field"].as_str().expect("field");
            match validate(kind, &case["json"]) {
                Ok(()) => failures.push(format!("{} invalid[{i}]: accepted", kind.name())),
                Err(e) if e.field != field => failures.push(format!(
                    "{} invalid[{i}]: failed at {:?}, fixture says {field:?} ({e})",
                    kind.name(),
                    e.field
                )),
                Err(_) => {}
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_fixture_file_is_a_known_kind() {
    let mut names: Vec<String> = std::fs::read_dir(fixture_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut expected: Vec<String> = BlockKind::ALL
        .iter()
        .map(|k| format!("{}.json", k.name()))
        .collect();
    expected.sort();
    assert_eq!(names, expected);
}

#[test]
fn kinds_round_trip_through_tags_and_names() {
    for kind in BlockKind::ALL {
        assert_eq!(BlockKind::from_tag(kind.tag()), Some(kind));
        assert_eq!(BlockKind::from_name(kind.name()), Some(kind));
        assert_eq!(kind.tag(), format!("cd-{}", kind.name()));
    }
    assert_eq!(BlockKind::from_tag("cd-nope"), None);
}

#[test]
fn faults_never_repeat_the_value() {
    let marker = "ZQXJ-marker-value";
    let cases = [
        (BlockKind::Callout, json!({"kind": marker, "text": "t"})),
        (
            BlockKind::Table,
            json!({"columns": [{"key": "a"}], "source": format!("https://{marker}")}),
        ),
        (
            BlockKind::Metrics,
            json!([{"label": "a", "value": {"x": marker}}]),
        ),
        (
            BlockKind::Code,
            json!({"path": "a.rs", "lines": [1, 2], "commit": marker}),
        ),
    ];
    for (kind, json) in cases {
        let e = validate(kind, &json).unwrap_err();
        assert!(!e.to_string().contains(marker), "{e}");
    }
}

#[test]
fn extracts_json_from_a_script_id() {
    let html = r##"<p>intro</p>
<cd-decision src="#d1"></cd-decision>
<script type="application/json" id="d1">{"decided": "Redis", "because": "deployed"}</script>"##;
    let x = extract(html);
    assert_eq!(x.blocks.len(), 1);
    let b = &x.blocks[0];
    assert_eq!(b.kind, BlockKind::Decision);
    assert_eq!(b.line, 2);
    assert_eq!(&html[b.offset..b.offset + 12], "<cd-decision");
    assert_eq!(b.source, Some(JsonSource::Script { id: "d1".into() }));
    assert_eq!(b.json.as_ref().unwrap()["decided"], "Redis");
    assert!(b.is_valid());
}

#[test]
fn extracts_json_from_a_data_attribute() {
    let html = r#"<cd-status data='{"items":[{"name":"lint","state":"done"}]}'></cd-status>
<cd-status data="{&quot;items&quot;:[]}"></cd-status>"#;
    let x = extract(html);
    assert_eq!(x.blocks.len(), 2);
    assert_eq!(x.blocks[0].source, Some(JsonSource::DataAttribute));
    assert!(x.blocks[0].is_valid());
    // Entities are decoded before parsing; the empty list then fails.
    assert_eq!(x.blocks[1].result.as_ref().unwrap_err().field, "items");
    assert_eq!(x.blocks[1].line, 2);
}

#[test]
fn callout_reads_attributes_and_inner_text() {
    let html =
        r#"<cd-callout kind="ask" by="Friday">Ship the <b>cache</b> &amp; flag?</cd-callout>"#;
    let x = extract(html);
    let b = &x.blocks[0];
    assert_eq!(b.source, Some(JsonSource::Attributes));
    assert_eq!(
        b.json,
        Some(json!({"kind": "ask", "by": "Friday", "text": "Ship the cache & flag?"}))
    );
    assert!(b.is_valid());
    let bad = extract(r#"<cd-callout kind="shout">x</cd-callout>"#);
    assert_eq!(bad.blocks[0].result.as_ref().unwrap_err().field, "kind");
    let empty = extract(r#"<cd-callout kind="note"></cd-callout>"#);
    assert_eq!(empty.blocks[0].result.as_ref().unwrap_err().field, "text");
}

#[test]
fn src_wins_over_data_and_attributes() {
    let html = r##"<cd-callout src="#c" data='{"kind":"risk","text":"from data"}' kind="note">inner</cd-callout>
<script type="application/json" id="c">{"kind":"ask","text":"from script"}</script>"##;
    let b = &extract(html).blocks[0];
    assert_eq!(b.json.as_ref().unwrap()["text"], "from script");
}

#[test]
fn missing_and_broken_json_are_faults() {
    let x = extract(
        r##"<cd-chart></cd-chart>
<cd-chart src="#nope"></cd-chart>
<cd-chart src="c1"></cd-chart>
<cd-chart data="{not json"></cd-chart>
<script type="text/plain" id="t">{}</script><cd-chart src="#t"></cd-chart>"##,
    );
    let fields: Vec<&str> = x
        .blocks
        .iter()
        .map(|b| b.result.as_ref().unwrap_err().field.as_str())
        .collect();
    assert_eq!(fields, vec!["", "src", "src", "data", "src"]);
    assert!(x.blocks.iter().all(|b| b.json.is_none()));
    assert_eq!(x.blocks[3].line, 4);
}

/// The typed cause is for a reader in this process. What is serialized, and
/// the English an agent or an older client reads, stay as they were.
#[test]
fn a_missing_json_fault_is_typed_and_reads_as_before() {
    let x = extract(
        r##"<cd-chart></cd-chart><cd-chart src=" c1 "></cd-chart><cd-chart src="#nope"></cd-chart>
<cd-chart data="{}"></cd-chart>"##,
    );
    let script = r#"<script type="application/json">"#;
    let want = [
        (
            Some(MissingJson::NoData),
            "",
            format!("has no JSON: give src=\"#id\" naming a {script}, or a data attribute"),
        ),
        (
            Some(MissingJson::BadSrc { src: " c1 ".into() }),
            "src",
            format!("must be \"#\" followed by the id of a {script}"),
        ),
        (
            Some(MissingJson::NoScript { id: "nope".into() }),
            "src",
            format!("names no {script} with that id in the document"),
        ),
    ];
    for (b, (missing, field, message)) in x.blocks.iter().zip(want) {
        let fault = b.result.as_ref().unwrap_err();
        assert_eq!(fault.missing, missing);
        let start = if field.is_empty() { "the block" } else { field };
        assert_eq!(fault.to_string(), format!("{start} {message}"));
        assert_eq!(
            serde_json::to_value(fault).unwrap(),
            json!({"field": field, "message": message})
        );
    }
    // JSON that fails its schema is not missing.
    let schema = x.blocks[3].result.as_ref().unwrap_err();
    assert_eq!(schema.missing, None);
}

#[test]
fn unknown_cd_tags_are_listed_separately() {
    let x = extract("<cd-widget></cd-widget>\n<cd-></cd->\n<cd-metrics data='[]'></cd-metrics>");
    assert_eq!(x.unknown.len(), 1);
    assert_eq!(x.unknown[0].tag, "cd-widget");
    assert_eq!(x.blocks.len(), 1);
    assert_eq!(x.blocks[0].line, 3);
}

#[test]
fn json_inside_comments_and_scripts_is_not_a_block() {
    let x = extract(
        r#"<!-- <cd-chart></cd-chart> --><script>const s = "<cd-chart></cd-chart>";</script>"#,
    );
    assert!(x.blocks.is_empty());
}

#[test]
fn paths_follow_source_path_rules() {
    for ok in ["a.csv", "reports/x.json", " a/b.png "] {
        assert_eq!(path_problem(ok), None, "{ok}");
    }
    for bad in [
        "",
        "/etc/passwd",
        "~/x",
        "C:/x",
        "..\\x",
        "a/../b",
        "https://x.example/a",
        "data:text/plain,hi",
        "file:x",
        "mailto:a@b",
    ] {
        assert!(path_problem(bad).is_some(), "{bad}");
    }
}

/// Not a shared case: in chat a `code` fence without `path` is plain code
/// (D16), so the chat parser gives no field. A `cd-code` tag is always a
/// block, so here it fails at `path`.
#[test]
fn cd_code_without_a_path_fails_at_path() {
    let e = validate(BlockKind::Code, &json!({"lines": [1, 2]})).unwrap_err();
    assert_eq!(e.field, "path");
    let x = extract(r#"<cd-code data='{"lines":[1,2]}'></cd-code>"#);
    assert_eq!(x.blocks[0].result.as_ref().unwrap_err().field, "path");
}

#[test]
fn numbers_print_like_js_string() {
    for (n, js) in [
        (0.0, "0"),
        (-0.0, "0"),
        (1.0, "1"),
        (-1.5, "-1.5"),
        (100.0, "100"),
        (0.1, "0.1"),
        (0.000001, "0.000001"),
        (1e-7, "1e-7"),
        (1.5e-7, "1.5e-7"),
        (123e-20, "1.23e-18"),
        (1e21, "1e+21"),
        (1.2345e21, "1.2345e+21"),
        (123456789012345680000.0, "123456789012345680000"),
        (2.5e20, "250000000000000000000"),
    ] {
        assert_eq!(js_number(n), js, "{n:e}");
    }
    // So a chart highlight on a tiny x value matches the label JS draws.
    let chart = json!({"type": "bar", "x": [1e-7, 2], "series": [{"name": "s", "values": [1, 2]}], "highlight": {"x": "1e-7"}});
    assert!(validate(BlockKind::Chart, &chart).is_ok());
}

#[test]
fn trimming_follows_js() {
    // U+FEFF is JS whitespace; U+0085 is not.
    assert_eq!(js_trim("\u{feff} a \u{3000}"), "a");
    assert_eq!(js_trim("\u{85}a\u{85}"), "\u{85}a\u{85}");
    let blank = json!({"kind": "note", "text": "\u{feff}\u{2028}"});
    assert_eq!(
        validate(BlockKind::Callout, &blank).unwrap_err().field,
        "text"
    );
    let nel = json!({"kind": "note", "text": "\u{85}"});
    assert!(validate(BlockKind::Callout, &nel).is_ok());
}

#[test]
fn integers_stop_at_the_safe_range() {
    let plan = |start: f64| json!({"caption": "c", "unit": "day", "steps": [{"name": "n", "start": start, "days": 1}]});
    assert!(validate(BlockKind::Plan, &plan(9_007_199_254_740_991.0)).is_ok());
    assert_eq!(
        validate(BlockKind::Plan, &plan(9_007_199_254_740_992.0))
            .unwrap_err()
            .field,
        "steps[0].start"
    );
}
