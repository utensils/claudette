//! Validation for links handed to the operating system's default handler.
//!
//! The app opens `http`, `https` and `mailto` links from chat, terminal output
//! and settings in the user's browser or mail client. Everything that reaches
//! the OS goes through [`normalize_external_url`] first: it parses the link
//! with the WHATWG URL parser, keeps only those three schemes, and returns the
//! parser's serialised form, so the handler always receives one canonical,
//! ASCII-only string.

use std::fmt;

/// Schemes [`normalize_external_url`] accepts.
pub const ALLOWED_SCHEMES: [&str; 3] = ["http", "https", "mailto"];

/// Why a link was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalUrlError {
    /// The input contains a control character (including tab, CR and LF).
    /// The URL parser would silently drop some of these, so the link the
    /// user saw would differ from the one opened; refuse it instead.
    ControlCharacter,
    /// The input is not a valid absolute URL.
    Invalid(String),
    /// The scheme is not one of [`ALLOWED_SCHEMES`].
    UnsupportedScheme(String),
}

impl fmt::Display for ExternalUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ControlCharacter => f.write_str("URL contains a control character"),
            Self::Invalid(reason) => write!(f, "invalid URL: {reason}"),
            Self::UnsupportedScheme(scheme) => write!(f, "unsupported URL scheme: {scheme}"),
        }
    }
}

impl std::error::Error for ExternalUrlError {}

/// Parse `input` and return the normalised form to hand to the OS opener.
///
/// - Refuses control characters anywhere in the input.
/// - Refuses anything that is not an absolute `http`, `https` or `mailto` URL.
/// - Returns the parser's serialisation: lower-cased scheme and host, IDN
///   hosts in punycode, and spaces, quotes and non-ASCII percent-encoded.
///   `mailto:` paths are opaque to the parser, so spaces and double quotes
///   left raw there are percent-encoded here; in a host they are refused.
///
/// The result is printable ASCII with no whitespace or double quotes.
pub fn normalize_external_url(input: &str) -> Result<String, ExternalUrlError> {
    if input.chars().any(char::is_control) {
        return Err(ExternalUrlError::ControlCharacter);
    }
    let parsed = url::Url::parse(input).map_err(|e| ExternalUrlError::Invalid(e.to_string()))?;
    let scheme = parsed.scheme();
    if !ALLOWED_SCHEMES.contains(&scheme) {
        return Err(ExternalUrlError::UnsupportedScheme(scheme.to_string()));
    }

    // A handler may receive the URL inside a quoted command line, so the
    // result must hold no space or double quote. The parser encodes both in
    // the path, query, fragment and userinfo of an `http(s)` URL, but leaves
    // them raw in two places: the host, where they are never legitimate, and
    // the opaque path of a `mailto:` URL, where encoding them keeps the
    // meaning (RFC 6068 requires it).
    let encode_raw = scheme == "mailto";
    let mut out = String::with_capacity(parsed.as_str().len());
    for c in parsed.as_str().chars() {
        let encoded = match c {
            ' ' => "%20",
            '"' => "%22",
            c if c.is_ascii_graphic() => {
                out.push(c);
                continue;
            }
            // The parser percent-encodes everything else; refuse rather than
            // pass on anything it unexpectedly left raw.
            _ => "",
        };
        if !encode_raw || encoded.is_empty() {
            return Err(ExternalUrlError::Invalid(format!(
                "URL contains {c:?} where it is not allowed"
            )));
        }
        out.push_str(encoded);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(input: &str) -> String {
        normalize_external_url(input).unwrap_or_else(|e| panic!("{input:?} rejected: {e}"))
    }

    #[test]
    fn accepts_legitimate_links() {
        let cases = [
            ("http://example.com", "http://example.com/"),
            (
                "https://github.com/utensils/claudette",
                "https://github.com/utensils/claudette",
            ),
            (
                "https://example.com/search?q=rust&page=2",
                "https://example.com/search?q=rust&page=2",
            ),
            (
                "https://example.com/docs#section-2",
                "https://example.com/docs#section-2",
            ),
            (
                "https://example.com/a%20b?x=%26%3D",
                "https://example.com/a%20b?x=%26%3D",
            ),
            (
                "https://bücher.example/straße?x=ü",
                "https://xn--bcher-kva.example/stra%C3%9Fe?x=%C3%BC",
            ),
            ("https://[::1]:8080/p", "https://[::1]:8080/p"),
            ("HTTPS://Example.COM/Path", "https://example.com/Path"),
            ("http://localhost:3000/", "http://localhost:3000/"),
            (
                "http://127.0.0.1:8080/api?x=1",
                "http://127.0.0.1:8080/api?x=1",
            ),
            (
                "https://example.com/page#séction",
                "https://example.com/page#s%C3%A9ction",
            ),
            (
                "mailto:jöhn@example.com?subject=ünï",
                "mailto:j%C3%B6hn@example.com?subject=%C3%BCn%C3%AF",
            ),
            ("mailto:user@example.com", "mailto:user@example.com"),
            (
                "mailto:user@example.com?subject=Hi%20there&body=a%26b",
                "mailto:user@example.com?subject=Hi%20there&body=a%26b",
            ),
            (
                "mailto:a@example.com,b@example.com?cc=c@example.com",
                "mailto:a@example.com,b@example.com?cc=c@example.com",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(ok(input), expected, "input {input:?}");
        }
    }

    #[test]
    fn rejects_other_schemes() {
        for input in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
            "ftp://example.com/",
            "ms-settings:display",
            "claudettepath:/tmp/x",
        ] {
            assert!(
                matches!(
                    normalize_external_url(input),
                    Err(ExternalUrlError::UnsupportedScheme(_))
                ),
                "{input:?} must be refused"
            );
        }
    }

    #[test]
    fn rejects_relative_and_empty_input() {
        for input in ["", "/some/path", "#section", "example.com", "https://"] {
            assert!(
                normalize_external_url(input).is_err(),
                "{input:?} must be refused"
            );
        }
    }

    #[test]
    fn rejects_control_characters_instead_of_stripping_them() {
        // The URL parser drops tab, CR and LF silently; the opener must not
        // receive a link different from the one shown.
        for input in [
            "https://example.com/a\nb",
            "https://example.com/a\r\nb",
            "https://example.com/a\tb",
            "https://example.com/a\0b",
            "https://example.com/a\u{7f}b",
            "https://example.com/a\u{85}b",
            "https://example.com/\n",
            "mailto:user@example.com\n",
        ] {
            assert_eq!(
                normalize_external_url(input),
                Err(ExternalUrlError::ControlCharacter),
                "{input:?}"
            );
        }
    }

    #[test]
    fn a_valid_prefix_does_not_admit_trailing_text() {
        // An allowed scheme followed by text that is not part of a URL must
        // either be refused or end up percent-encoded inside one URL.
        let out = ok("https://example.com/ b c");
        assert_eq!(out, "https://example.com/%20b%20c");
        assert!(normalize_external_url("https://exa mple.com/").is_err());
        // The parser accepts a raw quote in a host; it is still refused.
        assert!(normalize_external_url("https://example.com\"/").is_err());
        assert!(normalize_external_url("https://example.com\" x/").is_err());
    }

    #[test]
    fn output_never_contains_whitespace_or_quotes() {
        let inputs = [
            "https://example.com/a b?q=c d#e f",
            "https://example.com/a\"b?q=\"c\"#\"d\"",
            "https://example.com/'a'",
            "mailto:\"a b\"@example.com?subject=x y",
            "mailto:a\"b@example.com",
        ];
        for input in inputs {
            let out = ok(input);
            assert!(
                out.bytes().all(|b| b.is_ascii_graphic() && b != b'"'),
                "{input:?} normalised to {out:?}"
            );
        }
        assert_eq!(
            ok("mailto:\"a b\"@example.com?subject=x y"),
            "mailto:%22a%20b%22@example.com?subject=x%20y"
        );
    }

    #[test]
    fn ordinary_url_punctuation_is_kept_as_one_link() {
        // `&`, `|`, `^` and `%` are legal in URLs. They pass through unchanged;
        // the opener hands the whole string to the OS as a single argument.
        let cases = [
            "https://example.com/?a=1&b=2",
            "https://example.com/a|b",
            "https://example.com/a^b",
            "https://example.com/?a=%HOME%",
            "https://example.com/a'b",
        ];
        for input in cases {
            assert_eq!(ok(input), input);
        }
    }
}
