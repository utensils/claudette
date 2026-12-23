//! Reads a file's diff while the button is still down on its row, so letting
//! go shows it at once.
//!
//! One diff at a time is kept aside. It shows only if its row is clicked; a
//! press that turns into something else leaves nothing behind. The click reads
//! the diff again all the same: a file, the index or the base can change while
//! the button is down, and nobody may hear of it. That answer shows only if it
//! differs.

use std::time::{Duration, Instant};

use claudette::model::diff::DiffFile;

use crate::backend::{DiffSource, Event};
use crate::state::{AppState, Pane};

/// A button held longer than this reads the diff again.
const FRESH: Duration = Duration::from_millis(1500);

pub struct Ahead {
    workspace: String,
    path: String,
    source: DiffSource,
    request: u64,
    at: Instant,
    answers: Vec<Event>,
    /// The request of the pane it shows in, once clicked.
    shows: Option<u64>,
}

/// An answer to `request`, which another one asked for.
fn readdress(event: &mut Event, to: u64) {
    if let Event::FileDiff { request, .. } | Event::DiffContext { request, .. } = event {
        *request = to;
    }
}

/// The button went down on a row that a click opens as `source` of `file`.
pub fn ask(s: &mut AppState, workspace: &str, file: DiffFile, source: DiffSource) {
    if crate::backend::remote::ids::is_remote(workspace) {
        return;
    }
    let Some(pane) = crate::views::review::ask_diff(s, workspace, file, source) else {
        return;
    };
    s.diff_ahead = Some(Ahead {
        workspace: workspace.to_owned(),
        path: pane.path,
        source: pane.source,
        request: pane.request,
        at: Instant::now(),
        answers: Vec::new(),
        shows: None,
    });
}

/// Keep an answer aside if its diff is not open. Gives back an event that is
/// for an open one, or not for a diff.
pub fn intercept(s: &mut AppState, mut event: Event) -> Option<Event> {
    let (Event::FileDiff { request, .. } | Event::DiffContext { request, .. }) = &event else {
        return Some(event);
    };
    let Some(ahead) = s.diff_ahead.as_mut().filter(|a| a.request == *request) else {
        return Some(event);
    };
    let Some(shows) = ahead.shows else {
        ahead.answers.push(event);
        return None;
    };
    // The click's own answer may have come first.
    let empty = match (s.panes.get(&ahead.workspace), &event) {
        (Some(Pane::Diff(d)), Event::FileDiff { .. }) => d.diff.is_none(),
        (Some(Pane::Diff(d)), _) => d.context.is_none(),
        _ => false,
    };
    readdress(&mut event, shows);
    empty.then_some(event)
}

/// The diff opens as `request`: show what was read when its row was pressed.
pub fn open(s: &mut AppState, workspace: &str, path: &str, source: &DiffSource, request: u64) {
    let Some(mut a) = s.diff_ahead.take() else {
        return;
    };
    let same = a.workspace == workspace && a.path == path && a.source == *source;
    if !same || a.shows.is_some() || a.at.elapsed() >= FRESH {
        return;
    }
    let answers = std::mem::take(&mut a.answers);
    a.shows = Some(request);
    s.diff_ahead = Some(a);
    for mut answer in answers {
        readdress(&mut answer, request);
        s.apply_event(answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Command, Layer};
    use claudette::model::diff::{FileDiff, FileStatus};

    const UNSTAGED: Option<Layer> = Some(Layer::Unstaged);

    fn state() -> AppState {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        s.changes.entry("w".into()).or_default().merge_base = Some("base".into());
        s
    }

    fn file(path: &str) -> DiffFile {
        DiffFile {
            path: path.into(),
            status: FileStatus::Modified,
            additions: None,
            deletions: None,
        }
    }

    fn press(s: &mut AppState, path: &str) {
        ask(s, "w", file(path), DiffSource::Worktree { layer: UNSTAGED });
    }

    fn click(s: &mut AppState, path: &str) {
        crate::views::review::open_diff(s, "w", file(path), UNSTAGED);
    }

    /// The diffs asked for since the last call.
    fn asked(s: &mut AppState) -> Vec<(String, u64)> {
        let sent = std::mem::take(&mut s.outbox).into_iter();
        sent.filter_map(|c| match c {
            Command::LoadFileDiff { path, request, .. } => Some((path, request)),
            _ => None,
        })
        .collect()
    }

    fn answer(s: &mut AppState, path: &str, request: u64) {
        answer_with(s, path, request, false);
    }

    fn answer_with(s: &mut AppState, path: &str, request: u64, is_binary: bool) {
        let diff = FileDiff {
            path: path.into(),
            hunks: Vec::new(),
            is_binary,
        };
        s.apply_event(Event::FileDiff {
            workspace_id: "w".into(),
            request,
            result: Ok(diff.into()),
        });
    }

    fn shown(s: &AppState) -> Option<(&str, bool)> {
        match s.panes.get("w") {
            Some(Pane::Diff(d)) => Some((&d.path, d.diff.is_some())),
            _ => None,
        }
    }

    #[test]
    fn a_click_shows_what_its_press_read() {
        let mut s = state();
        press(&mut s, "a.rs");
        let [(_, request)] = asked(&mut s)[..] else {
            panic!("a press asks for the diff")
        };
        answer(&mut s, "a.rs", request);
        assert_eq!(shown(&s), None, "a press opens nothing");
        click(&mut s, "a.rs");
        assert_eq!(shown(&s), Some(("a.rs", true)));
    }

    #[test]
    fn a_change_while_the_button_was_down_shows() {
        let mut s = state();
        press(&mut s, "a.rs");
        let old = asked(&mut s)[0].1;
        answer(&mut s, "a.rs", old);
        click(&mut s, "a.rs");
        let new = asked(&mut s)[0].1;
        let binary = |s: &AppState| match s.panes.get("w") {
            Some(Pane::Diff(d)) => d.diff.as_ref().unwrap().as_ref().unwrap().is_binary,
            _ => panic!("no diff"),
        };
        assert!(!binary(&s));
        answer_with(&mut s, "a.rs", new, true);
        assert!(binary(&s), "what the click read wins");

        // Also when the answers come the wrong way round.
        press(&mut s, "a.rs");
        let old = asked(&mut s)[0].1;
        click(&mut s, "a.rs");
        let new = asked(&mut s)[0].1;
        answer_with(&mut s, "a.rs", new, true);
        answer(&mut s, "a.rs", old);
        assert!(binary(&s));
    }

    #[test]
    fn an_answer_after_the_click_shows_too() {
        let mut s = state();
        press(&mut s, "a.rs");
        let request = asked(&mut s)[0].1;
        click(&mut s, "a.rs");
        assert_eq!(shown(&s), Some(("a.rs", false)));
        answer(&mut s, "a.rs", request);
        assert_eq!(shown(&s), Some(("a.rs", true)));
    }

    #[test]
    fn a_press_on_another_row_is_not_used() {
        let mut s = state();
        press(&mut s, "a.rs");
        let request = asked(&mut s)[0].1;
        click(&mut s, "b.rs");
        assert_eq!(asked(&mut s)[0].0, "b.rs");
        answer(&mut s, "a.rs", request);
        assert_eq!(shown(&s), Some(("b.rs", false)));
    }
}
