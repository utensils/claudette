//! Comments, pairs and
//! indentation, for the languages the highlighter knows.
use crate::ui::syntax::Lang;

type Pair = (&'static str, &'static str);

/// Line comment token, block comment markers.
pub fn comments(lang: Lang, path: &str) -> (Option<&'static str>, Option<Pair>) {
    const C: Option<Pair> = Some(("/*", "*/"));
    match lang {
        Lang::Rust | Lang::TypeScript | Lang::Go | Lang::C | Lang::Json => (Some("//"), C),
        Lang::Generic if path.ends_with(".lua") => (Some("--"), Some(("--[[", "]]"))),
        Lang::Generic => (Some("//"), C),
        Lang::Nix => (Some("#"), C),
        Lang::Python => (Some("#"), Some(("'''", "'''"))),
        Lang::Yaml | Lang::Toml | Lang::Shell => (Some("#"), None),
        Lang::Sql => (Some("--"), C),
        Lang::Css => (None, C),
        Lang::Html | Lang::Markdown => (None, Some(("<!--", "-->"))),
        Lang::Plain | Lang::Diff | Lang::Plugin(_) => (None, None),
    }
}

/// The character that closes `open` when it is typed.
pub fn closer(lang: Lang, open: char) -> Option<char> {
    let quotes = match lang {
        Lang::Plain | Lang::Diff | Lang::Plugin(_) | Lang::Markdown => "",
        Lang::Rust | Lang::Json => "\"",
        Lang::TypeScript | Lang::Go | Lang::Shell => "\"'`",
        _ => "\"'",
    };
    Some(match open {
        '{' => '}',
        '[' => ']',
        '(' if lang != Lang::Json => ')',
        '<' if lang == Lang::Markdown => '>',
        q if quotes.contains(q) => q,
        _ => return None,
    })
}

/// The character that goes after a selection when `open` is typed over it.
pub fn surround(lang: Lang, open: char) -> Option<char> {
    match (lang, open) {
        (Lang::Rust | Lang::Plain | Lang::Plugin(_), '"' | '\'') => Some(open),
        (Lang::Markdown | Lang::Plain | Lang::Plugin(_), '`') => Some(open),
        (Lang::Html | Lang::Plain | Lang::Plugin(_), '<') => Some('>'),
        (Lang::Markdown, '{' | '<') => None,
        _ => closer(lang, open),
    }
}

/// These close a quote even inside a string or comment.
pub fn quotes_anywhere(lang: Lang) -> bool {
    matches!(lang, Lang::Yaml | Lang::Html | Lang::Shell | Lang::Sql)
}

/// The line starts a block that is told by its indentation alone.
pub fn opens_block(lang: Lang, before: &str) -> bool {
    let text = before.trim();
    match lang {
        Lang::Yaml => text.ends_with(':'),
        Lang::Python if text.ends_with(':') => {
            let word = text.split(|c: char| !c.is_alphanumeric()).next();
            matches!(
                word.unwrap_or_default(),
                "def"
                    | "class"
                    | "for"
                    | "if"
                    | "elif"
                    | "else"
                    | "while"
                    | "try"
                    | "with"
                    | "finally"
                    | "except"
                    | "async"
                    | "match"
                    | "case"
            )
        }
        Lang::Html => open_tag(text),
        _ => false,
    }
}

/// Ends with `<name …>`, not closed and not a void element.
fn open_tag(text: &str) -> bool {
    let Some(tag) = text.strip_suffix('>').and_then(|t| t.rsplit_once('<')) else {
        return false;
    };
    let name = tag.1.split(|c: char| c.is_whitespace()).next();
    let name = name.unwrap_or_default().to_ascii_lowercase();
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && !tag.1.ends_with('/')
        && !tag.1.contains('>')
        && !void(&name)
}

/// Elements that have no content and no closing tag.
pub fn void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "menuitem"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}
