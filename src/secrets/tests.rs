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
        "# comment\nSHORT=abc\nexport A_TOKEN=\"{v}-a\"\nB_KEY='{v}-b'\nC_SECRET={v}-c # trailing\n\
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
    std::fs::write(dir.path().join(".env"), format!("A_KEY={v}-root\n")).unwrap();
    std::fs::write(dir.path().join(".env.local"), format!("B_KEY={v}-local\n")).unwrap();
    std::fs::write(dir.path().join("env.txt"), format!("C_KEY={v}-other\n")).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/.env"), format!("D_KEY={v}-nested\n")).unwrap();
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

/// D24: ordinary settings never refuse a document.
#[test]
fn neutral_env_values_need_length_and_shape() {
    let token12 = ["fake", "Tok3n", "abc"].concat();
    let neutral32 = ["Fk3", &"x9Q".repeat(9), "zz"].concat();
    let env = EnvValues::from_text(&format!(
        "NODE_ENV=production\nAWS_PROFILE=development\nHOST=localhost:3000\n\
         API_TOKEN={token12}\nBUILD_ID={neutral32}\n\
         DOCS_URL=https://docs.example.com/guide/start\n\
         CACHE_DIR=/var/cache/some-long-folder/name\n\
         BIG_NUMBER=12345678901234567890123\n\
         WORD=supercalifragilisticexpialidocious\n\
         DATABASE_URL=postgres://app:{token12}@db.example.com/app\n"
    ));
    let hit = |text: &str| find(text, &env).is_some();
    assert_eq!(token12.len(), 12);
    assert_eq!(neutral32.len(), 32);
    assert!(!hit(
        "We ship to production in development, at localhost:3000."
    ));
    assert!(hit(&format!("token {token12}")));
    assert!(hit(&format!("id {neutral32}")));
    assert!(!hit("see https://docs.example.com/guide/start"));
    assert!(!hit("under /var/cache/some-long-folder/name"));
    assert!(!hit("12345678901234567890123"));
    assert!(!hit("supercalifragilisticexpialidocious"));
    // A URL holding a password counts whatever its key.
    let env = EnvValues::from_text(&format!(
        "UPSTREAM=https://bot:{token12}@git.example.com/repo\n"
    ));
    assert!(find(&format!("https://bot:{token12}@git.example.com/repo"), &env).is_some());
}

#[test]
fn example_env_files_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let v = fake(SecretKind::EnvValue);
    for (name, suffix) in [
        (".env.example", "example"),
        (".env.sample", "sample"),
        (".env-template", "template"),
        (".env.dist", "dist"),
        (".env.defaults", "defaults"),
        (".env.local.example", "nested-example"),
    ] {
        std::fs::write(dir.path().join(name), format!("API_KEY={v}-{suffix}\n")).unwrap();
    }
    for (name, suffix) in [
        (".env", "plain"),
        (".env.local", "local"),
        (".env.production", "production"),
        (".envrc", "rc"),
    ] {
        std::fs::write(
            dir.path().join(name),
            format!("export API_KEY={v}-{suffix}\n"),
        )
        .unwrap();
    }
    let env = EnvValues::load(dir.path());
    assert_eq!(env.len(), 4);
    assert!(find(&format!("{v}-example"), &env).is_none());
    assert!(find(&format!("{v}-nested-example"), &env).is_none());
    for suffix in ["plain", "local", "production", "rc"] {
        assert!(find(&format!("{v}-{suffix}"), &env).is_some(), "{suffix}");
    }
}

#[test]
fn env_file_names_match_in_any_case() {
    for name in [".env", ".Env", ".ENV", ".ENV.LOCAL", ".EnvRc"] {
        assert!(is_env_file_name(name), "{name}");
    }
    for name in [".ENV.EXAMPLE", ".Env.Sample", "env", "x.env", ".git"] {
        assert!(!is_env_file_name(name), "{name}");
    }
}

#[test]
fn sk_inside_identifiers_and_short_segments_is_not_a_key() {
    let none = EnvValues::empty();
    for text in [
        "class my-sk-component-name-2026 here",
        "under_sk-abcdefgh1234567890abcd",
        "x sk-component-name-is-long-2026-v2",
        "sk-only-short-1-2-3-4-5-6-7-8-9-10",
    ] {
        assert_eq!(find(text, &none), None, "{text}");
    }
    // A real-shaped key after punctuation still matches.
    let key = fake(SecretKind::SkApiKey);
    assert!(find(&format!("(\"{key}\")"), &none).is_some());
}

#[test]
fn aws_documentation_examples_are_not_secrets() {
    let none = EnvValues::empty();
    // AWS's published examples, assembled from pieces.
    let id = ["AK", "IA", "IOSFODNN7", "EXAMPLE"].concat();
    let secret = ["wJalrXUtnFEMI/K7MDENG/", "bPxRfiCY", "EXAMPLEKEY"].concat();
    assert_eq!(secret.len(), 40);
    let text = format!("aws_access_key_id = {id}\naws_secret_access_key = {secret}\n");
    assert_eq!(find(&text, &none), None);
}

#[test]
fn pgp_private_key_armor_is_found() {
    let armor = [
        "-----BEGIN PGP ",
        "PRIVATE KEY BLOCK-----\n",
        "Version: Fake 1.0\n",
        "Comment: fixture\n\n",
        &"lQOYBF".repeat(12),
        "\n-----END PGP PRIVATE KEY BLOCK-----\n",
    ]
    .concat();
    let text = format!("<pre>\n{armor}</pre>");
    assert_eq!(
        find(&text, &EnvValues::empty()),
        Some(SecretFinding {
            kind: SecretKind::PrivateKey,
            line: 2
        })
    );
    let public = armor.replace("PRIVATE", "PUBLIC");
    assert_eq!(find(&public, &EnvValues::empty()), None);
}
