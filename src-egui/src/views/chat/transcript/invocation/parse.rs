//! Display-only parsing of the already-redacted launch record.
//! Keep empty quoted values and the exact shell spelling for the copy action.

use std::sync::Arc;

pub(super) struct CommandLine {
    pub path: String,
    pub binary: String,
    pub summary: String,
    pub flags: Vec<(String, Option<String>)>,
    pub prompt: Option<String>,
}

#[derive(Default)]
struct Parser;

impl egui::cache::ComputerMut<&str, Option<Arc<CommandLine>>> for Parser {
    fn compute(&mut self, raw: &str) -> Option<Arc<CommandLine>> {
        parse(raw).map(Arc::new)
    }
}

pub(super) fn cached(ctx: &egui::Context, raw: &str) -> Option<Arc<CommandLine>> {
    ctx.memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Option<Arc<CommandLine>>, Parser>>()
            .get(raw)
            .clone()
    })
}

// The core quotes shell words containing metacharacters with single quotes.
// This also reads older double-quoted captures without expanding anything.
fn words(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut buf = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if quote.is_none() && matches!(ch, ' ' | '\t') {
            if started {
                tokens.push(std::mem::take(&mut buf));
                started = false;
            }
            continue;
        }
        started = true;
        if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ch == '\\' && quote != Some('\'') {
            let Some(next) = chars.next() else {
                buf.push(ch);
                break;
            };
            if quote == Some('"') && !matches!(next, '\\' | '"' | '$' | '\x60') {
                buf.push(ch);
            }
            buf.push(next);
        } else {
            buf.push(ch);
        }
    }
    if started {
        tokens.push(buf);
    }
    tokens
}

fn short(value: &str) -> String {
    let n = value.chars().count();
    if n <= 9 {
        return value.into();
    }
    value
        .chars()
        .take(4)
        .chain(['…'])
        .chain(value.chars().skip(n - 4))
        .collect()
}

fn is_flag(s: &str) -> bool {
    s.starts_with('-') && s != "-"
}
fn parse(raw: &str) -> Option<CommandLine> {
    let mut tokens = words(raw).into_iter().peekable();
    let path = tokens.next()?;
    let binary = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&path)
        .to_owned();
    let mut flags = Vec::new();
    let mut prompt = None;
    while let Some(token) = tokens.next() {
        if !is_flag(&token) {
            let mut rest = token;
            for word in tokens {
                rest.push(' ');
                rest.push_str(&word);
            }
            prompt = Some(rest);
            break;
        }
        if let Some((key, value)) = token.split_once('=')
            && key.starts_with("--")
            && key.len() > 2
        {
            flags.push((key.to_owned(), Some(value.to_owned())));
        } else {
            flags.push((token, tokens.next_if(|s| !is_flag(s))));
        }
    }
    let mut parts = vec![binary.clone()];
    for name in ["--model", "--session-id"] {
        if let Some((_, Some(value))) = flags.iter().find(|(flag, _)| flag == name)
            && !(value.starts_with('<') && value.ends_with('>'))
        {
            parts.push(short(value));
        }
    }
    match flags.len() {
        0 => {}
        1 => parts.push("1 flag".into()),
        n => parts.push(format!("{n} flags")),
    }
    Some(CommandLine {
        path,
        binary,
        flags,
        prompt,
        summary: parts.join(" · "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_shell_words_and_does_not_expand() {
        assert_eq!(
            words(r#"'agent'\''s path' "a\b\\c\$x" '' unquoted\ word "" \" end\"#),
            [
                "agent's path",
                r"a\b\c$x",
                "",
                "unquoted word",
                "",
                "\"",
                "end\\"
            ]
        );
        assert!(parse(" \t ").is_none());
    }
    #[test]
    fn summarizes_without_redaction_markers_and_separates_values() {
        let cmd=parse(r#"'C:\Demo Agent\claude.exe' --session-id aaaa-ββββ-最後四字 --model=haiku --debug --settings <redacted> --config=a=b '<prompt>'"#).unwrap();
        assert_eq!(cmd.summary, "claude.exe · haiku · aaaa…最後四字 · 5 flags");
        assert_eq!(cmd.flags[2].1, None);
        assert_eq!(cmd.flags[3].1.as_deref(), Some("<redacted>"));
        assert_eq!(cmd.flags[4].1.as_deref(), Some("a=b"));
        assert_eq!(cmd.prompt.as_deref(), Some("<prompt>"));
        assert_eq!(
            parse("claude --model <redacted>").unwrap().summary,
            "claude · 1 flag"
        );
        assert_eq!(
            parse("/bin/claude/ - file name").unwrap().prompt.as_deref(),
            Some("- file name")
        );
        assert_eq!(
            parse("claude --prompt -").unwrap().flags[0].1.as_deref(),
            Some("-")
        );
    }
}
