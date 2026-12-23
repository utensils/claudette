//! The signed Community registry: signature first, then parse.

use claudette::community::{ContributionSource, Registry};

use super::community_net::{self, flatten, plan_for, safe_hex, tarball_url, verify_and_parse};
use crate::backend::settings::fake_http::{self, serve};

const PROD_MSG: &[u8] =
    include_bytes!("../../../../../src/community/trust/test_fixtures/prod_test_message.bin");
const PROD_SIG: &[u8] = include_bytes!(
    "../../../../../src/community/trust/test_fixtures/prod_test_message.bin.minisig"
);
const TEST_SIG: &[u8] =
    include_bytes!("../../../../../src/community/trust/test_fixtures/test_message.bin.minisig");

fn registry_json() -> serde_json::Value {
    let src =
        serde_json::json!({"type":"in-tree","path":"plugins/scm/gitea","sha":"abc","sha256":"00"});
    serde_json::json!({
        "version": 1,
        "generated_at": "2026-12-01T00:00:00Z",
        "source": {"repo":"utensils/claudette-community","ref":"main","sha":"deadbeefcafe"},
        "themes": [{
            "id":"dusk","name":"Dusk","description":"Warm dark","color_scheme":"dark",
            "accent_preview":"#ff8800","version":"1.0.0","author":"a","license":"MIT",
            "submitted_at":"2026-01-01","source": {"type":"in-tree","path":"themes/dusk","sha":"t","sha256":"11"}
        }],
        "plugins": {
            "scm": [{
                "name":"gitea","display_name":"Gitea","version":"0.1.0","description":"Gitea PRs",
                "kind":"scm","required_clis":["tea"],"author":"b","license":"MIT",
                "submitted_at":"2026-01-01","source": src
            }],
            "env-provider": [],
            "language-grammar": []
        }
    })
}

#[test]
fn production_signature_verifies_before_parsing() {
    // A real production signature passes; the fixture is not a registry,
    // so the failure is the parse, proving the signature step ran first.
    let err = verify_and_parse(PROD_MSG, PROD_SIG).unwrap_err();
    assert!(err.starts_with("registry parse:"), "{err}");
}

#[test]
fn tampered_or_foreign_signatures_are_rejected() {
    let mut tampered = PROD_MSG.to_vec();
    tampered[3] ^= 1;
    let err = verify_and_parse(&tampered, PROD_SIG).unwrap_err();
    assert!(err.starts_with("registry signature:"), "{err}");
    // Signed by the test key, not the embedded production key.
    let err = verify_and_parse(PROD_MSG, TEST_SIG).unwrap_err();
    assert!(err.starts_with("registry signature:"), "{err}");
    let err = verify_and_parse(b"{}", b"").unwrap_err();
    assert!(err.starts_with("registry signature:"), "{err}");
}

#[tokio::test]
async fn fetch_rejects_an_unsigned_registry() {
    let body = registry_json().to_string();
    let srv = serve(vec![
        ("GET /registry.json", fake_http::json(200, &body)),
        (
            "GET /registry.json.sig",
            fake_http::json(200, "untrusted comment: x\nbogus\n"),
        ),
    ])
    .await;
    let err = community_net::fetch_registry_from(
        &format!("{}/registry.json", srv.base),
        &format!("{}/registry.json.sig", srv.base),
    )
    .await
    .unwrap_err();
    assert!(err.starts_with("registry signature:"), "{err}");
    let err = community_net::fetch_registry_from(
        &format!("{}/registry.json", srv.base),
        &format!("{}/missing.sig", srv.base),
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("registry signature fetch returned 404"),
        "{err}"
    );
}

#[test]
fn registry_entries_flatten_and_plan() {
    let reg: Registry = serde_json::from_value(registry_json()).unwrap();
    let rows = flatten(&reg);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].kind, "theme");
    assert_eq!(rows[1].kind, "plugin:scm");
    assert_eq!(rows[1].required_clis, ["tea"]);
    let plan = plan_for(&reg, "plugin:scm", "gitea").unwrap();
    assert_eq!(plan.registry_sha, "deadbeefcafe");
    assert_eq!(plan.granted_capabilities, ["tea"]);
    assert!(plan_for(&reg, "plugin:scm", "nope").is_err());
    assert!(plan_for(&reg, "bogus", "gitea").is_err());
    assert_eq!(
        tarball_url(&plan.source, "deadbeefcafe"),
        "https://codeload.github.com/utensils/claudette-community/tar.gz/deadbeefcafe"
    );
    let ext = ContributionSource::External {
        git_url: "https://x".into(),
        git_ref: "main".into(),
        sha: "s".into(),
        sha256: "h".into(),
        mirror_path: "mirrors/p.tar.gz".into(),
    };
    assert_eq!(
        tarball_url(&ext, "abc"),
        "https://raw.githubusercontent.com/utensils/claudette-community/abc/mirrors/p.tar.gz"
    );
}

#[test]
fn only_strict_hex_accents_are_drawn() {
    assert!(safe_hex("#ff8800").is_some());
    assert!(safe_hex("#ff880080").is_some());
    assert!(safe_hex("ff8800").is_none());
    assert!(safe_hex("#ff88").is_none());
    assert!(safe_hex("#gg8800").is_none());
    assert!(safe_hex("red").is_none());
}
