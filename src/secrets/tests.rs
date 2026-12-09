//! Every secret here is fake and assembled at runtime from pieces, so no
//! scanner (or GitHub push protection) finds a token in the repository.

use super::tests_support::fake;
use super::*;

const TOKEN_KINDS: [SecretKind; 7] = [
    SecretKind::AwsAccessKeyId,
    SecretKind::AwsSecretAccessKey,
    SecretKind::GithubToken,
    SecretKind::SkApiKey,
    SecretKind::SlackToken,
    SecretKind::PrivateKey,
    SecretKind::Jwt,
];

#[test]
fn each_token_format_is_found_with_its_line() {
    let none = EnvValues::empty();
    for kind in TOKEN_KINDS {
        let text = format!("<p>one</p>\n<p>two</p>\n<pre>{}</pre>\n", fake(kind));
        assert_eq!(
            find(&text, &none),
            Some(SecretFinding { kind, line: 3 }),
            "{kind:?}"
        );
    }
}

#[test]
fn a_clean_document_has_no_secret() {
    let html = include_str!("../documents/guide/fixture.html")
        .replace("/*THEME*/", include_str!("../documents/guide/theme.css"));
    assert_eq!(find(&html, &EnvValues::empty()), None);
}

#[test]
fn look_alikes_are_not_secrets() {
    let none = EnvValues::empty();
    let akia_short = ["AK", "IA", "FAKE0000"].concat();
    let akia_long = ["AK", "IA", &"FAKE".repeat(5)].concat();
    let jwt_short = ["ey", "Jab.ey", "Jcd.ef"].concat();
    let pem_public = ["-----BEGIN ", "PUBLIC KEY-----\n", &"A".repeat(64)].concat();
    let pem_header_only = ["-----BEGIN ", "PRIVATE KEY-----\n...\n"].concat();
    let gh_short = ["gh", "p_", "short"].concat();
    for text in [
        "task-manager-with-many-words-1234567890",
        "risk-assessment-2026-plan-for-q1-and-q2",
        "sk-this-is-only-letters-and-dashes-here",
        "sk-short1",
        &akia_short,
        &akia_long,
        &jwt_short,
        &pem_public,
        &pem_header_only,
        &gh_short,
        "secret_access_key: (set in the vault)",
    ] {
        assert_eq!(find(text, &none), None, "{text}");
    }
}

#[test]
fn the_earliest_secret_wins() {
    let text = format!(
        "a\n{}\nb\n{}\n",
        fake(SecretKind::Jwt),
        fake(SecretKind::AwsAccessKeyId)
    );
    assert_eq!(
        find(&text, &EnvValues::empty()),
        Some(SecretFinding {
            kind: SecretKind::Jwt,
            line: 2
        })
    );
}

#[test]
fn env_values_parse_quotes_exports_and_comments() {
    let v = fake(SecretKind::EnvValue);
    let env = EnvValues::from_text(&format!(
        "# comment\nSHORT=abc\nexport A=\"{v}-a\"\nB='{v}-b'\nC={v}-c # trailing\n\
         not a line\nD=\n"
    ));
    assert_eq!(env.len(), 3);
    for suffix in ["a", "b", "c"] {
        let text = format!("x\nvalue is {v}-{suffix}!\n");
        assert_eq!(
            find(&text, &env),
            Some(SecretFinding {
                kind: SecretKind::EnvValue,
                line: 2
            })
        );
    }
    // Short values never count.
    assert_eq!(find("abc", &env), None);
    assert_eq!(find(&format!("{v}-d"), &env), None);
}

#[test]
fn env_files_are_read_from_the_root_only() {
    let dir = tempfile::tempdir().unwrap();
    let v = fake(SecretKind::EnvValue);
    std::fs::write(dir.path().join(".env"), format!("A={v}-root\n")).unwrap();
    std::fs::write(dir.path().join(".env.local"), format!("B={v}-local\n")).unwrap();
    std::fs::write(dir.path().join("env.txt"), format!("C={v}-other\n")).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/.env"), format!("D={v}-nested\n")).unwrap();
    let env = EnvValues::load(dir.path());
    assert_eq!(env.len(), 2);
    assert!(find(&format!("{v}-root"), &env).is_some());
    assert!(find(&format!("{v}-local"), &env).is_some());
    assert!(find(&format!("{v}-other"), &env).is_none());
    assert!(find(&format!("{v}-nested"), &env).is_none());
}

#[test]
fn a_dot_env_directory_and_a_missing_root_are_fine() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".env")).unwrap();
    assert!(EnvValues::load(dir.path()).is_empty());
    assert!(EnvValues::load(&dir.path().join("missing")).is_empty());
}

#[test]
fn kinds_have_stable_names() {
    for kind in TOKEN_KINDS.into_iter().chain([SecretKind::EnvValue]) {
        assert!(!kind.as_str().is_empty());
        assert!(!kind.describe().is_empty());
    }
    assert_eq!(SecretKind::EnvValue.as_str(), "env_value");
}
