//! What a pull request of a workflow says.
//!
//! Made of what the owner asked for, the plan they approved, the changes they
//! asked for after it, and the names of the steps that checked the commit. The
//! request can notify somebody or close an issue, as if the owner had opened the
//! pull request by hand. Nothing else does (see [`defuse`]). There is no place for the output of a
//! command, which may hold secrets, and [`Checked`] takes none.

use self::defuse::Lines;
use crate::git::message::readable;

mod defuse;

const MAX_TITLE_CHARS: usize = 120;
const MAX_REQUEST_CHARS: usize = 4_000;
/// The text is an argument of `gh`, and all arguments of a command on Windows
/// have room for 32,767 characters together.
const MAX_PLAN_CHARS: usize = 12_000;
/// Of all the notes together.
const MAX_NOTES_CHARS: usize = 4_000;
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

/// What the plan became.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Planned {
    /// The plan the work followed.
    pub plan: Option<String>,
    /// What the owner asked to change after it, oldest first.
    pub notes: Vec<String>,
}

/// The title and the body. `otherwise` is the title when the request is empty.
pub fn compose(
    request: &str,
    planned: &Planned,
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
        &first.unwrap_or_else(|| one_line(&readable(otherwise))),
        MAX_TITLE_CHARS,
    );

    let mut parts = Vec::new();
    if !request.is_empty() {
        parts.push(material(&request, MAX_REQUEST_CHARS, By::Request));
    }
    if !checked.is_empty() {
        let mut list = vec!["## Checked".to_string(), String::new()];
        for Checked { step, outcome } in checked.iter().take(MAX_CHECKS) {
            // Made readable before it is cut: half a token shows no more that
            // it is one. A workflow can come from a file of the repository.
            let line = readable(&format!("{}: {}", one_line(step), one_line(outcome)));
            list.push(format!("- {}", material(&line, MAX_CHECK_CHARS, By::Other)));
        }
        parts.push(list.join("\n"));
    }
    let plan = readable(planned.plan.as_deref().unwrap_or_default());
    if !plan.is_empty() {
        parts.push(format!(
            "## Plan\n\n{}",
            material(&plan, MAX_PLAN_CHARS, By::Other)
        ));
    }
    let asked = notes(&planned.notes);
    if !asked.is_empty() {
        let after = if plan.is_empty() {
            ""
        } else {
            " after the plan"
        };
        parts.push(format!("## Changes asked for{after}\n\n{asked}"));
    }
    (title, parts.join("\n\n"))
}

fn heading_text(line: &str) -> String {
    line.trim_start_matches(['#', ' ', '\t']).to_string()
}

/// The notes as a list. The newest count most, so older ones make room.
fn notes(notes: &[String]) -> String {
    let notes = notes.iter().map(|note| readable(note));
    let notes: Vec<String> = notes.filter(|note| !note.is_empty()).collect();
    let mut room = MAX_NOTES_CHARS;
    let mut items = Vec::new();
    for note in notes.iter().rev() {
        let chars = note.chars().count();
        if chars > room && !items.is_empty() {
            items.push("- (Earlier ones are left out.)".to_string());
            break;
        }
        let note = material(note, room, By::Other);
        items.push(format!("- {}", note.replace('\n', "\n  ")));
        room = room.saturating_sub(chars);
    }
    items.reverse();
    items.join("\n")
}

/// What a text may do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    /// The owner's request: what it mentions or closes is meant.
    Request,
    Other,
}

/// Text others wrote, so that it stays text: GitLab carries out a line such as
/// `/merge` in a description, as the person who opens the merge request. Only
/// in the request anything else has an effect.
fn material(text: &str, limit: usize, by: By) -> String {
    let text = cut(text, limit);
    let mut lines = Lines::of(&text);
    let mut after = text.lines().skip(1);
    let mut kept = Vec::new();
    for line in lines.by_ref() {
        let next = after.next().unwrap_or_default();
        let said = match by {
            By::Request => line.text.to_string(),
            By::Other => line.defused(next),
        };
        let start = said.trim_start();
        kept.push(match start.strip_prefix('/').filter(|_| !line.fenced) {
            Some(rest) => format!("{}\\/{rest}", &said[..said.len() - start.len()]),
            None => said,
        });
    }
    // Cut off or never closed, it would take in what follows.
    kept.extend(lines.closing());
    kept.join("\n")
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

    fn compose(
        request: &str,
        plan: Option<&str>,
        checked: &[Checked<'_>],
        otherwise: &str,
    ) -> (String, String) {
        let planned = Planned {
            plan: plan.map(str::to_string),
            notes: Vec::new(),
        };
        super::compose(request, &planned, checked, otherwise)
    }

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
        let plan = "\\/merge\n  \\/assign @\u{200b}me\na /merge b\nhttps://***@\u{200b}example.com";
        assert_eq!(body, format!("\\/close\n\n## Plan\n\n{plan}"));
    }

    /// A plan about packages, with an issue in it.
    #[test]
    fn what_a_bot_wrote_notifies_nobody_and_closes_nothing() {
        // `|` stands where the text is broken up.
        for (said, shown) in [
            (
                "add @types/node and @org/team",
                "add @|types/node and @|org/team",
            ),
            ("(@me), _@me_ and **@me**", "(@|me), _@|me_ and **@|me**"),
            ("fixes #12", "fixes| #12"),
            (
                "This Fixes: #12, and closed o/r#3",
                "This Fixes|: #12, and closed| o/r#3",
            ),
            ("**Closes** [#1](u)", "**Closes|** [#1](u)"),
            (
                "resolves GH-1, implements issue #2",
                "resolves| GH-1, implements| issue #2",
            ),
            (
                "fix https://github.com/o/r/issues/1",
                "fix| https://github.com/o/r/issues/1",
            ),
            ("it fixes\n#12", "it fixes|\n#12"),
            ("- bug-fix #3", "- bug-fix| #3"),
            // Nothing happens because of these.
            ("fix the button, see #12", "fix the button, see #12"),
            (
                "the prefix #1 and a@b.example",
                "the prefix #1 and a@b.example",
            ),
            ("https://example.com/@me/x", "https://example.com/@me/x"),
            (
                "`@types/node` and ``fixes ` #1``",
                "`@|types/node` and ``fixes ` #1``",
            ),
            // No code, or nobody can tell.
            ("a ` b\n` @me `", "a ` b\n` @|me `"),
            ("\\` @me `", "\\` @|me `"),
            ("```x``` @me", "```x``` @|me"),
            (
                "- a\n  ```\n  @x\n@me\n```\n@me",
                "- a\n  ```\n  @|x\n@|me\n```\n@|me",
            ),
            (
                "- ```sh\n  npm i\n  ```\n  Ask @org/team, fixes #12",
                "- ```sh\n  npm i\n  ```\n  Ask @|org/team, fixes| #12",
            ),
            ("> ```\n> x\n\n```\n@me", "> ```\n> x\n\n```\n@|me"),
            (
                "1. <details>\n```\n\n@me\n```",
                "1. <details>\n```\n\n@|me\n```",
            ),
            (
                "```\n      ```\n@x\n```\n@me",
                "```\n      ```\n@|x\n```\n@|me",
            ),
            ("a\n    ```\n    @me", "a\n    ```\n    @|me"),
            (
                "&#64;me, &commat;me and fixes &#35;1",
                "&|#64;me, &|commat;me and fixes| &|#35;1",
            ),
            ("é@me", "é@|me"),
            ("`&#64;me` & co", "`&|#64;me` & co"),
            ("<a title=\"`\">@me</a> `", "<a title=\"`\">@|me</a> `"),
            ("```\nx @me\n```", "```\nx @|me\n```"),
        ] {
            let shown = shown.replace('|', "\u{200b}");
            assert_eq!(material(said, 1_000, By::Other), shown, "{said}");
            assert_eq!(material(said, 1_000, By::Request), said);
        }
        // The cells of a table are split before code is looked for.
        let row = material("| ` | @me fixes #12 | ` |", 1_000, By::Other);
        assert_eq!(row, "| ` | @\u{200b}me fixes\u{200b} #12 | ` |");
    }

    #[test]
    fn code_in_a_fence_stays_as_it_is() {
        for code in [
            "```sh\n/usr/bin/env x\n```",
            "~~~\n/merge\n```\n/close\n~~~",
            "````\n```\n/merge\n````",
            "1. Check it\n\n   ```js\n   // no validation\n   ```",
            "1. Run\n\n     ```\n     /bin/ls x\n     ```",
        ] {
            let text = format!("{code}\n/merge @me");
            let (_, body) = compose(&text, Some(&text), &[], "");
            let plan = format!("{code}\n\\/merge @\u{200b}me");
            let request = format!("{code}\n\\/merge @me");
            assert_eq!(body, format!("{request}\n\n## Plan\n\n{plan}"));
        }
    }

    /// The site may see a fence end earlier or later than it is seen here.
    #[test]
    fn a_line_is_no_command_where_a_fence_is_in_doubt() {
        // `|` stands for the backslash.
        for text in [
            "- ```sh\n  npm i\n  ```\n  |/merge",
            "> ```\n> x\n\n```\n|/merge",
            "1. <details>\n```\n\n|/merge\n```",
            "- a\n  ```\n  x\n|/merge\n```\n|/merge",
            "```\n      ```\nx\n```\n|/merge",
            "```\nx\n```\u{a0}\n```\n|/merge",
            "a\n    ```\n    |/merge",
            "a\n\u{a0}\n    ```\n    |/merge",
        ] {
            let shown = text.replace('|', "\\");
            for by in [By::Request, By::Other] {
                let said = material(&text.replace('|', ""), 1_000, by);
                assert_eq!(said, shown, "{text}");
            }
        }
    }

    /// Cut first, half of it would be left.
    #[test]
    fn a_credential_at_the_limit_is_left_out() {
        for limit in [
            MAX_TITLE_CHARS,
            MAX_CHECK_CHARS,
            MAX_REQUEST_CHARS,
            MAX_PLAN_CHARS,
        ] {
            for secret in ["https://bob:s3cret@example.com", "ghp_s3cret"] {
                // The cut falls into the secret.
                let text = format!("{} {secret}", "x".repeat(limit - 15));
                let check = Checked {
                    step: &text,
                    outcome: "passed",
                };
                let (title, body) = compose(&text, Some(&text), &[check], "");
                let (otherwise, _) = compose("", None, &[], &text);
                for said in [title, body, otherwise] {
                    assert!(!said.contains("s3"), "{limit}: {said}");
                    assert!(!said.contains("bob"), "{limit}: {said}");
                }
            }
        }
    }

    #[test]
    fn the_changes_asked_for_follow_the_plan() {
        let body = |plan: Option<&str>, notes: &[&str]| {
            let planned = Planned {
                plan: plan.map(str::to_string),
                notes: notes.iter().map(|note| note.to_string()).collect(),
            };
            super::compose("Do it", &planned, &[], "").1
        };
        let asked = ["Throw a RangeError.\n/merge", "Tell @me, ghp_s3cret"];
        assert_eq!(
            body(Some("1. No validation"), &asked),
            "Do it\n\n## Plan\n\n1. No validation\n\n## Changes asked for after the plan\n\n\
             - Throw a RangeError.\n  \\/merge\n- Tell @\u{200b}me, ***"
        );
        assert_eq!(body(Some("p"), &[" "]), "Do it\n\n## Plan\n\np");
        assert_eq!(body(None, &["a"]), "Do it\n\n## Changes asked for\n\n- a");
        // The newest stay.
        let long = "x".repeat(3_000);
        let many = body(None, &["first", &long, "last"]);
        assert!(
            many.ends_with("- last") && many.contains("- first\n"),
            "{many}"
        );
        let many = body(None, &[&long, &long, "last"]);
        assert!(
            many.contains("- (Earlier ones are left out.)\n- x"),
            "{many}"
        );
        let one = body(None, &[&"y".repeat(50_000)]);
        assert!(one.chars().count() < MAX_NOTES_CHARS + 100);
    }
}
