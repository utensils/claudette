//! Fake secrets for tests across the crate. Every one is assembled at
//! runtime from pieces, so no scanner (or GitHub push protection) finds a
//! token in the repository.

use super::SecretKind;

/// A fake secret of `kind`, built from pieces.
pub(crate) fn fake(kind: SecretKind) -> String {
    let rep = |s: &str, n: usize| s.repeat(n);
    match kind {
        SecretKind::AwsAccessKeyId => ["AK", "IA", &rep("FAKE", 3), "0000"].concat(),
        SecretKind::AwsSecretAccessKey => {
            ["aws_secret_access_key = ", &rep("fAkE", 5), &rep("0/+9", 5)].concat()
        }
        SecretKind::GithubToken => ["gh", "p_", &rep("Fake0", 8)].concat(),
        SecretKind::SkApiKey => ["s", "k-", "ant-", &rep("fake1", 6)].concat(),
        SecretKind::SlackToken => ["xo", "xb-", "1111-2222-", &rep("fake", 4)].concat(),
        SecretKind::PrivateKey => [
            "-----",
            "BEGIN RSA PRIVATE ",
            "KEY-----\n",
            &rep("FAKEfake", 8),
            "\n-----END RSA PRIVATE KEY-----",
        ]
        .concat(),
        SecretKind::Jwt => [
            "ey",
            "J",
            &rep("hbGci", 3),
            ".",
            "ey",
            "J",
            &rep("zdWIi", 3),
            ".",
            &rep("c2ln", 4),
        ]
        .concat(),
        SecretKind::EnvValue => ["fake-", "env-", "value-", "42"].concat(),
    }
}

/// Panics if `text` holds any 6-character slice of `secret`.
pub(crate) fn assert_no_slice(secret: &str, text: &str) {
    let chars: Vec<char> = secret.chars().collect();
    for w in chars.windows(6) {
        let slice: String = w.iter().collect();
        assert!(
            !text.contains(&slice),
            "output holds part of the secret: {slice:?}"
        );
    }
}
