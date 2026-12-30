//! Titles, descriptions and a command's time limit.

use super::validation::errors;
use super::*;
use crate::workflow::DefinitionError as E;
use crate::workflow::text::TextProblem as P;

/// `plan-to-pr` with one field set on the workflow, or on a step.
fn with(step: Option<&str>, field: &str, value: Value) -> Value {
    let mut def = plan_to_pr();
    match step {
        Some(step) => def["steps"][step][field] = value,
        None => def[field] = value,
    }
    def
}

fn bad(step: Option<&str>, field: &str, problem: P, max: usize) -> E {
    E::BadText {
        step: step.map(str::to_string),
        field: field.into(),
        problem,
        max,
    }
}

/// One step of each type, by name.
const EACH_TYPE: [&str; 5] = ["plan", "approve", "checks", "open_pr", "done"];

#[test]
fn every_text_field_has_its_limit_in_characters() {
    let mut fields = vec![(None, "title", 80), (None, "description", 300)];
    fields.extend(EACH_TYPE.map(|step| (Some(step), "title", 80)));
    for (step, field, max) in fields {
        // Three bytes each, so a limit in bytes would refuse the first.
        let fits = "\u{8A9E}".repeat(max);
        assert_eq!(errors(with(step, field, json!(fits))), []);
        let long = "\u{8A9E}".repeat(max + 1);
        let error = bad(step, field, P::TooLong, max);
        assert_eq!(errors(with(step, field, json!(long))), [error]);
    }
}

#[test]
fn text_is_one_plain_line() {
    for c in [
        '\n', '\r', '\t', '\0', '\u{1b}', '\u{7f}', '\u{85}', '\u{2028}', '\u{2029}', '\u{202A}',
        '\u{202E}', '\u{2066}', '\u{2069}',
    ] {
        let text = json!(format!("Open{c}PR"));
        for (step, field, max) in [
            (None, "title", 80),
            (None, "description", 300),
            (Some("done"), "title", 80),
        ] {
            let error = bad(step, field, P::NotPlain, max);
            assert_eq!(errors(with(step, field, text.clone())), [error], "{c:?}");
        }
    }
    // Joined emoji and right-to-left text are plain.
    for text in [
        "\u{1F469}\u{200D}\u{1F4BB} Fix",
        "\u{26A0}\u{FE0F} Check",
        "\u{5D0}\u{200F}!",
        "PR\u{200E} 1",
        "\u{628}\u{61C}1",
        "\u{645}\u{6CC}\u{200C}\u{62E}",
    ] {
        assert_eq!(errors(with(None, "title", json!(text))), [], "{text:?}");
    }
}

/// Otherwise an approval step could be shown with no name, or hide text.
#[test]
fn text_has_no_invisible_characters() {
    for c in [
        '\u{200B}',
        '\u{FEFF}',
        '\u{2060}',
        '\u{00AD}',
        '\u{3164}',
        '\u{2800}',
        '\u{206E}',
        '\u{E0041}',
        '\u{034F}',
        '\u{FE00}',
        '\u{1D159}',
        '\u{13430}',
    ] {
        for text in [format!("{c}"), format!("Approve{c}this")] {
            let error = bad(Some("approve"), "title", P::NotPlain, 80);
            let def = with(Some("approve"), "title", json!(text));
            assert_eq!(errors(def), [error], "{c:?}");
        }
    }
    // Allowed beside something visible, but not alone.
    for c in [
        '\u{200E}', '\u{200F}', '\u{61C}', '\u{200C}', '\u{200D}', '\u{FE0F}', '\u{A0}', '\u{3000}',
    ] {
        let error = bad(Some("approve"), "title", P::Blank, 80);
        let def = with(Some("approve"), "title", json!(format!("{c} {c}")));
        assert_eq!(errors(def), [error], "{c:?}");
    }
}

#[test]
fn an_empty_text_is_refused_and_null_is_none() {
    for text in ["", "  "] {
        let error = bad(None, "title", P::Blank, 80);
        assert_eq!(errors(with(None, "title", json!(text))), [error]);
    }
    let read = Workflow::from_value(with(None, "title", Value::Null)).unwrap();
    let written = serde_json::to_value(&read).unwrap();
    assert!(written.get("title").is_none());
}

#[test]
fn only_command_steps_have_a_time_limit_and_it_is_bounded() {
    let limit = |step, minutes: Value| errors(with(Some(step), "timeout_minutes", minutes));
    for minutes in [1, 240] {
        assert_eq!(limit("checks", json!(minutes)), []);
    }
    for value in [0, 241] {
        let error = E::LimitOutOfRange {
            step: "checks".into(),
            field: "timeout_minutes".into(),
            value,
            min: 1,
            max: 240,
        };
        assert_eq!(limit("checks", json!(value)), [error]);
    }
    for (step, minutes) in [
        ("checks", json!(-1)),
        ("checks", json!(1.5)),
        ("plan", json!(5)),
    ] {
        assert!(matches!(limit(step, minutes)[..], [E::Malformed { .. }]));
    }
}

#[test]
fn the_new_fields_are_written_as_they_were_read() {
    let mut def = with(None, "title", json!("Plan to PR"));
    def["description"] = json!("From a plan to a pull request.");
    def["steps"]["checks"]["timeout_minutes"] = json!(30);
    for step in EACH_TYPE {
        def["steps"][step]["title"] = json!(format!("Step {step}"));
    }
    let workflow = Workflow::from_value(def.clone()).unwrap();
    let written = serde_json::to_value(&workflow).unwrap();
    for field in ["title", "description"] {
        assert_eq!(written[field], def[field]);
    }
    assert_eq!(written["steps"]["checks"]["timeout_minutes"], 30);
    for step in EACH_TYPE {
        assert_eq!(written["steps"][step]["title"], def["steps"][step]["title"]);
    }
}

/// Written by the version before these fields.
#[test]
fn an_older_definition_is_written_back_unchanged() {
    let old = include_str!("before_titles.json").trim_end();
    let workflow = Workflow::parse(old).unwrap();
    assert_eq!(serde_json::to_string(&workflow).unwrap(), old);
}
