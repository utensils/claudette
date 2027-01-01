//! What git and the tools around it say, made fit to keep and to show.

/// How the access tokens of GitHub and GitLab begin.
const TOKENS: [&str; 7] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
];
/// Stands where something was taken out.
const HIDDEN: &str = "***";

/// `text` without terminal codes, and without what may be a credential: the
/// name and password in a URL (`https://name:password@host/`), and a token of
/// GitHub or GitLab wherever it is. A secret a hook prints in another form
/// stays: nobody can tell it from the rest.
pub fn readable(text: &str) -> String {
    without_tokens(&without_user_info(&plain(text)))
        .trim()
        .to_string()
}

fn plain(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.next_if_eq(&'[').is_some() {
            // Up to the letter that ends the code.
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        } else if matches!(c, '\n' | '\t') || !c.is_control() {
            kept.push(c);
        }
    }
    kept
}

fn without_user_info(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        kept.push_str(before);
        let end = |c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#');
        let host = &after[..after.find(end).unwrap_or(after.len())];
        rest = match host.rfind('@') {
            Some(at) => {
                kept.push_str(HIDDEN);
                &after[at..]
            }
            None => after,
        };
    }
    kept + rest
}

fn without_tokens(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    let next = |rest: &str| TOKENS.iter().filter_map(|token| rest.find(token)).min();
    while let Some(at) = next(rest) {
        kept.push_str(&rest[..at]);
        kept.push_str(HIDDEN);
        let token = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        rest = rest[at..].trim_start_matches(token);
    }
    kept + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_and_terminal_codes_are_left_out() {
        for (said, shown) in [
            (
                "unable to access 'https://bob:s3cret@example.com/a/b.git/': 403",
                "unable to access 'https://***@example.com/a/b.git/': 403",
            ),
            (
                "to https://s3cret@example.com and ssh://git@h:22/x",
                "to https://***@example.com and ssh://***@h:22/x",
            ),
            (
                "https://bob:pa'ss@word@example.com",
                "https://***@example.com",
            ),
            ("remote: ghp_Ab1_x is revoked", "remote: *** is revoked"),
            ("PRIVATE-TOKEN=glpat-a-b_1, ok", "PRIVATE-TOKEN=***, ok"),
            (
                "\x1b[1;31mremote:\x1b[0m no\x07\n\tway",
                "remote: no\n\tway",
            ),
            (
                "git@github.com:a/b and https://example.com/@me",
                "git@github.com:a/b and https://example.com/@me",
            ),
            ("ends in \x1b[", "ends in"),
        ] {
            assert_eq!(readable(said), shown);
        }
    }
}
