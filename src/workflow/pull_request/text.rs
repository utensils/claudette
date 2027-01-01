//! What a pull request of a workflow says.
//!
//! Made of what the owner asked for, the plan they approved and the names of
//! the steps that checked the commit. There is no place for the output of a
//! command, which may hold secrets, and [`Checked`] takes none.

use crate::git::message::readable;

const MAX_TITLE_CHARS: usize = 120;
const MAX_REQUEST_CHARS: usize = 4_000;
/// The text is an argument of `gh`, and all arguments of a command on Windows
/// have room for 32,767 characters together.
const MAX_PLAN_CHARS: usize = 12_000;
const MAX_CHECKS: usize = 50;
const MAX_CHECK_CHARS: usize = 200;

/// A step that had a result for the commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked<'a> {
    /// What people call the step.
    pub step: &'a str,
    /// The name of its outcome, such as `passed`.
    pub outcome: &'a str,
}

/// The title and the body. `otherwise` is the title when the request is empty.
pub fn compose(
    request: &str,
    plan: Option<&str>,
    checked: &[Checked<'_>],
    otherwise: &str,
) -> (String, String) {
    let request = readable(request);
    let lines = request
        .lines()
        .map(heading_text)
        .map(|line| one_line(&line));
    let first = lines.into_iter().find(|line| !line.is_empty());
    let title = cut(
        &first.unwrap_or_else(|| one_line(otherwise)),
        MAX_TITLE_CHARS,
    );

    let mut parts = Vec::new();
    if !request.is_empty() {
        parts.push(material(&request, MAX_REQUEST_CHARS));
    }
    if !checked.is_empty() {
        let mut list = vec!["## Checked".to_string(), String::new()];
        for Checked { step, outcome } in checked.iter().take(MAX_CHECKS) {
            let line = format!("{}: {}", one_line(step), one_line(outcome));
            list.push(format!("- {}", cut(&line, MAX_CHECK_CHARS)));
        }
        parts.push(list.join("\n"));
    }
    let plan = readable(plan.unwrap_or_default());
    if !plan.is_empty() {
        parts.push(format!("## Plan\n\n{}", material(&plan, MAX_PLAN_CHARS)));
    }
    (title, parts.join("\n\n"))
}

fn heading_text(line: &str) -> String {
    line.trim_start_matches(['#', ' ', '\t']).to_string()
}

/// Text others wrote, so that it stays text: GitLab carries out a line such as
/// `/merge` in a description, as the person who opens the merge request.
fn material(text: &str, limit: usize) -> String {
    let text = cut(text, limit);
    let mut fence = None;
    let mut lines = Vec::new();
    for line in text.lines() {
        let start = line.trim_start();
        match fence {
            None if start.starts_with("```") => fence = Some("```"),
            None if start.starts_with("~~~") => fence = Some("~~~"),
            Some(open) if start.starts_with(open) => fence = None,
            _ => {}
        }
        lines.push(match start.strip_prefix('/') {
            Some(rest) => format!("{}\\/{rest}", &line[..line.len() - start.len()]),
            None => line.to_string(),
        });
    }
    // Cut off or never closed, it would take in what follows.
    lines.extend(fence.map(str::to_string));
    lines.join("\n")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit - 3).collect();
    format!("{}...", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECKED: [Checked<'_>; 2] = [
        Checked {
            step: "Run the checks",
            outcome: "passed",
        },
        Checked {
            step: "Review",
            outcome: "clean",
        },
    ];

    #[test]
    fn a_pull_request_says_what_was_asked_checked_and_planned() {
        let (title, body) = compose(
            "\n# Add a  dark mode\n\nWith a switch.",
            Some("1. Colors\n2. Switch"),
            &CHECKED,
            "-",
        );
        assert_eq!(title, "Add a dark mode");
        assert_eq!(
            body,
            "# Add a  dark mode\n\nWith a switch.\n\n\
             ## Checked\n\n- Run the checks: passed\n- Review: clean\n\n\
             ## Plan\n\n1. Colors\n2. Switch"
        );
        assert_eq!(compose(" \n", None, &[], "a b"), ("a b".into(), "".into()));
    }

    #[test]
    fn long_text_is_cut_and_keeps_its_fences_closed() {
        let long = format!("```\n{}", "é".repeat(50_000));
        let (title, body) = compose(&"é".repeat(5_000), Some(&long), &CHECKED, "");
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS);
        assert!(body.ends_with("...\n```"), "{}", &body[body.len() - 40..]);
        assert!(body.encode_utf16().count() < 20_000);
        let (_, body) = compose("~~~\nopen", None, &CHECKED, "");
        assert!(body.starts_with("~~~\nopen\n~~~\n\n## Checked"), "{body}");
    }

    /// GitLab would merge, or give somebody else the merge request.
    #[test]
    fn a_line_is_never_a_command_and_credentials_are_left_out() {
        let plan = "/merge\n  /assign @me\na /merge b\nhttps://a:b@example.com";
        let (_, body) = compose("/close", Some(plan), &[], "");
        let plan = "\\/merge\n  \\/assign @me\na /merge b\nhttps://***@example.com";
        assert_eq!(body, format!("\\/close\n\n## Plan\n\n{plan}"));
    }
}
