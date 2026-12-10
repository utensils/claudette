use clap::Parser;
use claudette::rpc::RpcError;

use super::*;

#[derive(Parser)]
struct Wrap {
    #[command(subcommand)]
    action: Action,
}

fn parse(args: &[&str]) -> Result<Action, clap::Error> {
    Wrap::try_parse_from(std::iter::once("doc").chain(args.iter().copied())).map(|w| w.action)
}

fn file_with(bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.html");
    std::fs::write(&path, bytes).unwrap();
    (dir, path)
}

#[test]
fn a_file_at_the_limit_is_read_and_one_byte_over_is_refused() {
    let (_d, ok) = file_with(&vec![b'a'; MAX_HTML_BYTES]);
    assert_eq!(read_html(&ok).unwrap().len(), MAX_HTML_BYTES);
    let (_d, big) = file_with(&vec![b'a'; MAX_HTML_BYTES + 1]);
    let err = read_html(&big).unwrap_err();
    assert!(
        err.contains("5000001 bytes") && err.contains("limited to 5000000"),
        "{err}"
    );
    assert!(!err.contains('\n'));
}

#[test]
fn unreadable_input_is_a_one_line_error() {
    let (dir, text) = file_with(b"<p>ok</p>");
    let missing = dir.path().join("nope.html");
    let err = read_html(&missing).unwrap_err();
    assert!(
        err.contains("nope.html") && err.contains("no such file"),
        "{err}"
    );
    let err = read_html(dir.path()).unwrap_err();
    assert!(err.contains("not a file"), "{err}");
    let (_d, bad) = file_with(&[b'<', b'p', b'>', 0xff, 0xfe]);
    let err = read_html(&bad).unwrap_err();
    assert!(err.contains("not valid UTF-8"), "{err}");
    for e in [err.clone(), read_html(&missing).unwrap_err()] {
        assert!(!e.contains('\n'));
    }
    assert_eq!(read_html(&text).unwrap(), "<p>ok</p>");
}

#[test]
fn published_output_names_id_version_url_then_one_warning_per_line() {
    let value = json!({
        "id": "d1", "version": 2, "url": "claudette-doc://d1/v2",
        "warnings": [
            { "code": "blocked_script_host", "message": "script from evil.example is blocked" },
            { "code": "blocked_image_host", "message": "image from x.example is blocked" },
        ],
    });
    assert_eq!(
        render_published(&value),
        "published d1 v2 \u{b7} claudette-doc://d1/v2\n\
         warning: script from evil.example is blocked\n\
         warning: image from x.example is blocked\n"
    );
    let clean = json!({ "id": "d1", "version": 1, "url": "claudette-doc://d1/v1", "warnings": [] });
    assert_eq!(
        render_published(&clean),
        "published d1 v1 \u{b7} claudette-doc://d1/v1\n"
    );
}

#[test]
fn search_output_is_one_line_per_document() {
    let value = json!({ "count": 2, "results": [
        { "id": "a", "title": "Flakes", "current_version": 3, "tags": ["ci", "nightly"] },
        { "id": "b", "title": "Plan", "current_version": 1, "tags": [] },
    ]});
    assert_eq!(
        render_hits(&value),
        "a  v3  Flakes  [ci, nightly]\nb  v1  Plan\n"
    );
    assert_eq!(
        render_hits(&json!({ "count": 0, "results": [] })),
        "no documents\n"
    );
}

fn conflict_error() -> ipc::CallError {
    let body = json!({
        "error": "version_conflict",
        "message": "The document moved on from version 1 to 3; nothing was saved.",
        "base_version": 1, "current_version": 3,
        "changes_since": [
            { "number": 2, "source": "mcp", "author": { "harness": "claude_code" }, "change_summary": "two" },
            { "number": 3, "source": "cli", "author": { "harness": "CLI" }, "change_summary": null },
        ],
        "diff": { "added": 2, "removed": 1 }, "diff_summary": "+2 \u{2212}1",
    });
    ipc::CallError::Server(RpcError {
        code: -1,
        message: body.to_string(),
        data: None,
    })
}

#[test]
fn a_conflict_prints_what_changed() {
    let text = render_error(conflict_error(), false).to_string();
    assert_eq!(
        text,
        "The document moved on from version 1 to 3; nothing was saved.\n  \
         v2 (mcp, claude_code): two\n  v3 (cli, CLI)\n  \
         lines changed since your base: +2 \u{2212}1\n  \
         retry without --base-version, or with --base-version 3"
    );
}

#[test]
fn json_mode_passes_the_error_body_through_and_other_errors_stay_plain() {
    let text = render_error(conflict_error(), true).to_string();
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["error"],
        "version_conflict"
    );
    let plain = ipc::CallError::Server(RpcError {
        code: -1,
        message: "doc.publish is only available to the local CLI".into(),
        data: None,
    });
    assert_eq!(
        render_error(plain, false).to_string(),
        "doc.publish is only available to the local CLI"
    );
}

#[test]
fn publish_flags_parse_and_misuse_is_refused() {
    let Ok(Action::Publish {
        file,
        id,
        tags,
        base_version,
        ..
    }) = parse(&[
        "publish",
        "r.html",
        "--id",
        "d1",
        "--summary",
        "s",
        "--base-version",
        "4",
    ])
    else {
        panic!("should parse");
    };
    assert_eq!(
        (file, id, tags, base_version),
        ("r.html".into(), Some("d1".into()), vec![], Some(4))
    );
    let Ok(Action::Publish { tags, .. }) = parse(&[
        "publish", "r.html", "--title", "T", "--tag", "ci", "--tag", "x",
    ]) else {
        panic!("should parse");
    };
    assert_eq!(tags, ["ci", "x"]);
    // Title with --id, and --base-version without --id, are usage errors.
    assert!(parse(&["publish", "r.html", "--id", "d", "--title", "T"]).is_err());
    assert!(parse(&["publish", "r.html", "--base-version", "1"]).is_err());
    assert!(parse(&["publish"]).is_err());
}

#[test]
fn link_flags_split_kind_target_and_label() {
    assert_eq!(
        parse_link("url:https://example.com/spec:Spec").unwrap(),
        json!({"kind": "url", "target": "https://example.com/spec", "label": "Spec"})
    );
    // The :// of a URL and a port stay in the target.
    assert_eq!(
        parse_link("url:https://example.com").unwrap(),
        json!({"kind": "url", "target": "https://example.com"})
    );
    assert_eq!(
        parse_link("url:https://example.com:8080/x").unwrap(),
        json!({"kind": "url", "target": "https://example.com:8080/x"})
    );
    assert_eq!(
        parse_link("workspace:docs/adr.md:The ADR").unwrap(),
        json!({"kind": "workspace", "target": "docs/adr.md", "label": "The ADR"})
    );
    assert!(parse_link("ftp:x").is_err());
    assert!(parse_link("nocolon").is_err());
    assert!(parse_link("document:").is_err());
}

#[test]
fn meta_sends_only_the_flags_given() {
    let Action::Meta(args) = parse(&[
        "meta",
        "d1",
        "--status",
        "accepted",
        "--for",
        "Ops",
        "--reviewer",
        "Sam",
        "--reviewer",
        "Ana",
        "--link",
        "url:https://x.io",
    ])
    .unwrap() else {
        panic!("not meta");
    };
    let p = meta_params(&args);
    assert_eq!(
        p,
        json!({
            "id": "d1",
            "status": "accepted",
            "for": "Ops",
            "reviewers": ["Sam", "Ana"],
            "links": [{"kind": "url", "target": "https://x.io"}],
        })
    );
    assert!(parse(&["meta", "d1", "--status", "done"]).is_err());
}

#[test]
fn clear_flags_send_empty_lists_and_conflict_with_values() {
    let Action::Meta(args) = parse(&["meta", "d1", "--clear-reviewers", "--clear-links"]).unwrap()
    else {
        panic!("not meta");
    };
    assert_eq!(
        meta_params(&args),
        json!({ "id": "d1", "reviewers": [], "links": [] })
    );
    assert!(parse(&["meta", "d1", "--clear-reviewers", "--reviewer", "Sam"]).is_err());
    assert!(parse(&["meta", "d1", "--clear-links", "--link", "url:https://x.io"]).is_err());
}

#[test]
fn a_secret_refusal_prints_kind_line_and_hint() {
    let body = json!({
        "error": "secret_detected",
        "message": "Line 4 holds what looks like a GitHub token. Documents never store secrets, so nothing was saved.",
        "secret_kind": "github_token",
        "line": 4,
        "hint": "Take the secret out of the HTML (refer to it by name instead), then retry.",
    });
    let err = ipc::CallError::Server(RpcError {
        code: -1,
        message: body.to_string(),
        data: None,
    });
    assert_eq!(
        render_error(err, false).to_string(),
        "Line 4 holds what looks like a GitHub token. Documents never store secrets, so nothing \
         was saved.\n  Take the secret out of the HTML (refer to it by name instead), then retry."
    );
}

#[test]
fn the_cores_refusal_renders_without_the_secret() {
    use claudette::documents::error::DocumentError;
    use claudette::secrets::{EnvValues, find};

    // Fake, assembled from pieces.
    let token = ["gh", "p_", &"Fake0".repeat(8)].concat();
    let found = find(&format!("<p>a</p>\n<p>{token}</p>"), &EnvValues::empty()).unwrap();
    let body = serde_json::to_string(&DocumentError::SecretDetected(found).body()).unwrap();
    let call = || {
        ipc::CallError::Server(RpcError {
            code: -1,
            message: body.clone(),
            data: None,
        })
    };
    for json in [false, true] {
        let text = render_error(call(), json).to_string();
        assert!(text.contains("Line 2"), "{text}");
        let chars: Vec<char> = token.chars().collect();
        for w in chars.windows(6) {
            let slice: String = w.iter().collect();
            assert!(!text.contains(&slice), "holds {slice:?}: {text}");
        }
    }
}

#[test]
fn decisions_output_is_one_line_per_decision() {
    let value = json!({ "count": 2, "kind": "decisions", "results": [
        { "decided": "Use Postgres", "status": "accepted", "written_at": "2026-12-09T10:00:00.000000Z",
          "document": { "id": "b", "title": "New plan" }, "superseded_by": null },
        { "decided": "Use MySQL", "status": "superseded", "written_at": "2026-12-01T10:00:00.000000Z",
          "document": { "id": "a", "title": "Old plan" },
          "superseded_by": { "id": "b", "title": "New plan" } },
    ]});
    assert_eq!(
        render_decisions(&value),
        "2026-12-09  accepted  Use Postgres  \u{b7} New plan (b)\n\
         2026-12-01  superseded  Use MySQL  \u{b7} Old plan (a)  \u{b7} superseded by New plan (b)\n"
    );
    assert_eq!(
        render_decisions(&json!({ "count": 0, "results": [] })),
        "no decisions\n"
    );
}

/// `--decisions` switches the search; `--status` needs it and takes only
/// the four statuses; plain `doc search` parses as before.
#[test]
fn decision_search_flags_parse_and_misuse_is_refused() {
    let Ok(Action::Search {
        query,
        decisions,
        status,
        ..
    }) = parse(&["search", "sqlite", "--decisions", "--status", "accepted"])
    else {
        panic!("did not parse");
    };
    assert_eq!(
        (query.as_deref(), decisions, status.as_deref()),
        (Some("sqlite"), true, Some("accepted"))
    );
    assert!(matches!(
        parse(&["search", "flake"]),
        Ok(Action::Search {
            decisions: false,
            status: None,
            ..
        })
    ));
    assert!(parse(&["search", "--status", "accepted"]).is_err());
    assert!(parse(&["search", "--decisions", "--status", "done"]).is_err());
}

/// An app from before `doc.decisions` answers "Unknown method"; the CLI
/// says to update the app. Other errors render as before.
#[test]
fn decisions_against_an_older_app_says_to_update_it() {
    let old_app = ipc::CallError::Server(RpcError {
        code: -1,
        message: "Unknown method: doc.decisions".into(),
        data: None,
    });
    let msg = render_decisions_error(old_app, false).to_string();
    assert!(msg.starts_with("Unknown method: doc.decisions"), "{msg}");
    assert!(msg.contains("update the Claudette app"), "{msg}");
    let other = render_decisions_error(conflict_error(), false).to_string();
    assert!(!other.contains("update the Claudette app"), "{other}");
}
