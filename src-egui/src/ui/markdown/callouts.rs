//! Claude Code's `★ Insight ─────` blocks, rewritten to
//! the HTML the parser turns into callouts. Fenced code is left alone, except a
//! bare fence that holds nothing but a callout.

const RULE: char = '─';

fn header(label: &str) -> String {
    let label = label.trim();
    let mut chars = label.chars();
    if let (Some(icon), Some(gap)) = (chars.next(), chars.next())
        && gap.is_whitespace()
    {
        let rest = chars.as_str().trim_start();
        return format!("<span class=\"cc-callout-icon\">{icon}</span> {rest}");
    }
    label.into()
}

fn html(label: &str, content: &str) -> String {
    format!(
        "\n\n<div class=\"cc-callout\"><div class=\"cc-callout-header\">{}</div>\n\n{}\n\n</div>\n\n",
        header(label),
        content.trim()
    )
}

/// Bytes of the run of rules at the start of `s`, when at least `least` long.
fn rules(s: &str, least: usize) -> Option<usize> {
    let end = s.find(|c| c != RULE).unwrap_or(s.len());
    (end / RULE.len_utf8() >= least).then_some(end)
}

/// `` `Label ───` `` at the start of `s`: the label, and where it ends.
fn ticked_header(s: &str) -> Option<(&str, usize)> {
    let body = s.strip_prefix('`')?;
    let label = body.find([RULE, '`']).filter(|&i| i > 0)?;
    let end = label + rules(&body[label..], 3)?;
    body[end..]
        .starts_with('`')
        .then_some((&body[..label], end + 2))
}

/// The next `` `─────` ``, as a range.
fn ticked_rule(s: &str) -> Option<(usize, usize)> {
    s.match_indices('`').find_map(|(i, _)| {
        let end = i + 1 + rules(&s[i + 1..], 5)?;
        s[end..].starts_with('`').then_some((i, end + 1))
    })
}

fn ticked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('`') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some((label, end)) = ticked_header(rest) {
            let after = &rest[end..];
            if let Some((from, to)) = ticked_rule(after) {
                out.push_str(&html(label, &after[..from]));
                rest = &after[to..];
            } else {
                out.push_str(&format!(
                    "\n\n<div class=\"cc-callout-header\">{}</div>\n\n",
                    header(label)
                ));
                rest = after;
            }
        } else if let Some((0, end)) = ticked_rule(rest) {
            out.push_str("\n\n<hr class=\"cc-callout-rule\" />\n\n");
            rest = &rest[end..];
        } else {
            out.push('`');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// A bare `Label ─────` line; indented code is not one.
fn bare_header(line: &str) -> Option<&str> {
    if line.starts_with("    ") || line.starts_with('\t') {
        return None;
    }
    let at = line.find(RULE).filter(|&i| i > 0)?;
    let end = at + rules(&line[at..], 3)?;
    line[end..].trim().is_empty().then_some(&line[..at])
}

fn bare_rule(line: &str) -> bool {
    rules(line, 5).is_some_and(|end| line[end..].trim().is_empty())
}

fn bare(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if let Some(label) = bare_header(lines[i])
            && let Some(n) = lines[i + 1..].iter().position(|l| bare_rule(l))
        {
            out.push(html(label, &lines[i + 1..i + 1 + n].join("\n")));
            i += n + 2;
        } else {
            out.push(lines[i].into());
            i += 1;
        }
    }
    out.join("\n")
}

/// An opening fence's mark and info string.
fn fence(line: &str) -> Option<(&str, &str)> {
    let body = line.trim_start_matches(' ');
    if line.len() - body.len() > 3 {
        return None;
    }
    let c = body.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let end = body.find(|x| x != c).unwrap_or(body.len());
    let info = &body[end..];
    (end >= 3 && !(c == '`' && info.contains('`'))).then_some((&body[..end], info.trim()))
}

fn unwrap(body: &[&str]) -> Option<String> {
    let text = body.join("\n");
    let (first, rest) = text.trim().split_once('\n')?;
    let (content, last) = rest.rsplit_once('\n').unwrap_or(("", rest));
    let label = bare_header(first).filter(|l| !l.trim().is_empty())?;
    bare_rule(last.trim_start()).then(|| html(label, content))
}

pub(super) fn preprocess(text: &str) -> String {
    let prose = |lines: &mut Vec<&str>, out: &mut Vec<String>| {
        if !lines.is_empty() {
            out.push(ticked(&bare(&lines.join("\n"))));
            lines.clear();
        }
    };
    let lines: Vec<&str> = text.split('\n').collect();
    let (mut out, mut buf) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < lines.len() {
        let Some((mark, info)) = fence(lines[i]) else {
            buf.push(lines[i]);
            i += 1;
            continue;
        };
        prose(&mut buf, &mut out);
        let body = &lines[i + 1..];
        let close = body.iter().position(|l| {
            fence(l).is_some_and(|(m, info)| {
                info.is_empty() && m.starts_with(&mark[..1]) && m.len() >= mark.len()
            })
        });
        let end = close.map_or(lines.len(), |n| i + n + 2);
        match close
            .filter(|_| info.is_empty())
            .and_then(|n| unwrap(&body[..n]))
        {
            Some(callout) => out.push(callout),
            None => out.push(lines[i..end].join("\n")),
        }
        i = end;
    }
    prose(&mut buf, &mut out);
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: &str = "★ Insight ─────────";
    const END: &str = "─────────";

    #[test]
    fn both_spellings_and_a_bare_fence_become_a_callout() {
        let want = html("★ Insight ", "body");
        assert!(want.contains("cc-callout-icon\">★</span> Insight"));
        let ticks = format!("`{TOP}`\nbody\n`{END}`");
        assert_eq!(preprocess(&ticks), want);
        assert_eq!(preprocess(&format!("{TOP}\nbody\n{END}")), want);
        assert_eq!(preprocess(&format!("```\n{TOP}\nbody\n{END}\n```")), want);
    }

    #[test]
    fn code_and_loose_pieces() {
        for same in [
            format!("```text\n{TOP}\nbody\n{END}\n```"),
            format!("```\n{TOP}\nbody\n{END}"),
            format!("    {TOP}\n    body"),
            "a `code` b\n\n— plain".into(),
        ] {
            assert_eq!(preprocess(&same), same);
        }
        let open = preprocess(&format!("`{TOP}`\nstill typing"));
        assert!(open.contains("<div class=\"cc-callout-header\">") && open.contains("typing"));
        assert!(!open.contains("cc-callout\""));
        assert!(preprocess(&format!("x `{END}`")).contains("cc-callout-rule"));
    }
}
