//! What the composer holds besides its text: shell mode (`!`), prompt
//! history (Shift+↑/↓), picked `@` files and the `ultrathink` rule.
use std::ops::Range;

use claudette::model::ChatRole;

use super::PastedBlock;
use crate::doc_refs::MessageRef;
use crate::state::AppState;

#[derive(Debug, Clone, Default)]
pub struct Input {
    /// The draft is a command for the workspace's terminal, not a message.
    pub shell: bool,
    /// Commands run from here, each after the user message it followed.
    ran: Vec<(Option<String>, String)>,
    recall: Option<Recall>,
    /// Files chosen in the `@` picker. One counts while its token is in
    /// the text, so nothing has to be undone when a token is edited.
    pub mentioned: Vec<String>,
    pub mention: super::mention::Picker,
}

#[derive(Debug, Clone)]
struct Recall {
    index: usize,
    /// The draft to come back to.
    text: String,
    shell: bool,
    pasted: Vec<PastedBlock>,
    refs: Vec<MessageRef>,
}

impl Input {
    /// A draft that starts with `!` becomes a command. Returns whether it did.
    pub fn enter_shell(&mut self, text: &mut String) -> bool {
        if self.shell || !text.starts_with('!') {
            return false;
        }
        text.remove(0);
        self.shell = true;
        true
    }

    pub fn mentions_in(&self, text: &str) -> Vec<String> {
        let found = |path: &&String| text.contains(&format!("@{path}"));
        self.mentioned.iter().filter(found).cloned().collect()
    }

    pub fn mention(&mut self, path: String) {
        if !self.mentioned.contains(&path) {
            self.mentioned.push(path);
        }
    }

    pub fn sent(&mut self) {
        self.recall = None;
    }
}

/// `normalizeShellCommand`.
fn command(draft: &str) -> &str {
    let draft = draft.trim();
    draft.strip_prefix('!').map_or(draft, str::trim_start)
}

/// Take a shell-mode draft. `None`: it is a message. `Some("")`: nothing to run.
pub fn take_command(s: &mut AppState, cs: &str) -> Option<String> {
    let c = s.composers.get_mut(cs)?;
    c.input.enter_shell(&mut c.text);
    if !c.input.shell {
        return None;
    }
    let command = command(&super::expand_pasted(&c.text, &c.pasted)).to_owned();
    if command.is_empty() {
        return Some(command);
    }
    let after = s.transcripts.get(cs).and_then(|t| {
        let mut messages = t.messages.iter().rev();
        messages.find(|m| m.role == ChatRole::User)
    });
    let after = after.map(|m| m.id.clone());
    c.input.ran.push((after, command.clone()));
    c.input.sent();
    c.input.shell = false;
    c.text.clear();
    c.pasted.clear();
    Some(command)
}

/// Sent messages and run commands, oldest first; a command keeps its `!`.
fn history(s: &AppState, cs: &str) -> Vec<String> {
    let ran = s.composers.get(cs).map_or(&[][..], |c| &c.input.ran);
    let messages = s.transcripts.get(cs).map_or(&[][..], |t| &t.messages);
    let user = || messages.iter().filter(|m| m.role == ChatRole::User);
    let known = |id: &Option<String>| id.as_ref().is_some_and(|id| user().any(|m| m.id == *id));
    let bang = |(_, command): &(_, String)| format!("!{command}");
    // A command whose message is not loaded came before all that are.
    let mut out: Vec<String> = ran.iter().filter(|r| !known(&r.0)).map(bang).collect();
    for m in user() {
        out.push(m.content.clone());
        let next = ran.iter().filter(|r| r.0.as_ref() == Some(&m.id));
        out.extend(next.map(bang));
    }
    out
}

/// Shift+↑ (`back`) and Shift+↓. Returns whether the draft changed.
pub fn recall(s: &mut AppState, cs: &str, back: bool) -> bool {
    let entries = history(s, cs);
    let refs = s.documents.refs.get(cs).cloned().unwrap_or_default();
    let c = s.composer(cs);
    let index = match (&c.input.recall, back) {
        (None, true) => entries.len().checked_sub(1),
        (Some(r), true) => Some(r.index.min(entries.len()).saturating_sub(1)),
        (Some(r), false) => Some(r.index + 1),
        (None, false) => None,
    };
    let Some(index) = index else {
        return false;
    };
    if let Some(entry) = entries.get(index) {
        let draft = c.input.recall.take().unwrap_or_else(|| Recall {
            index,
            text: std::mem::take(&mut c.text),
            shell: c.input.shell,
            pasted: std::mem::take(&mut c.pasted),
            refs,
        });
        c.input.recall = Some(Recall { index, ..draft });
        c.input.shell = false;
        let (text, refs) = crate::doc_refs::parse_message_refs(entry);
        c.text = text;
        c.input.enter_shell(&mut c.text);
        s.documents.refs.insert(cs.to_owned(), refs);
        return true;
    }
    let Some(draft) = c.input.recall.take() else {
        return false;
    };
    c.text = draft.text;
    c.input.shell = draft.shell;
    c.pasted = draft.pasted;
    s.documents.refs.insert(cs.to_owned(), draft.refs);
    true
}

/// `resolveUltrathinkEffort`: the word raises a lower effort to high.
pub fn effort(prompt: &str, current: Option<String>) -> Option<String> {
    match current.as_deref() {
        Some("xhigh" | "max") => current,
        _ if ultrathink(prompt).next().is_some() => Some("high".into()),
        _ => current,
    }
}

const WORD: &str = "ultrathink";

/// Where the whole word `ultrathink` stands in `text`, in any case.
pub fn ultrathink(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let bytes = text.as_bytes();
    (0..(bytes.len() + 1).saturating_sub(WORD.len())).filter_map(move |start| {
        let range = start..start + WORD.len();
        (bytes[range.clone()].eq_ignore_ascii_case(WORD.as_bytes())
            && !word(start.checked_sub(1).and_then(|i| bytes.get(i)))
            && !word(bytes.get(range.end)))
        .then_some(range)
    })
}

/// The collapsed-paste tokens in `text`, in order.
pub fn paste_tokens(text: &str, blocks: &[PastedBlock]) -> Vec<Range<usize>> {
    let find = |b: &PastedBlock| {
        let marker = b.marker();
        text.find(marker).map(|at| at..at + marker.len())
    };
    let mut found: Vec<_> = blocks.iter().filter_map(find).collect();
    found.sort_by_key(|r| r.start);
    found
}

/// Backspace or Delete at a paste token removes all of it. `caret` and the
/// result count characters.
pub fn delete_token(
    text: &mut String,
    blocks: &[PastedBlock],
    caret: usize,
    forward: bool,
) -> Option<usize> {
    let at = text.char_indices().nth(caret).map_or(text.len(), |c| c.0);
    let hit = |r: &Range<usize>| {
        if forward {
            r.start <= at && at < r.end
        } else {
            r.start < at && at <= r.end
        }
    };
    let token = paste_tokens(text, blocks).into_iter().find(hit)?;
    let start = text[..token.start].chars().count();
    text.replace_range(token, "");
    Some(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Transcript;

    fn sent(id: &str, role: ChatRole, content: &str) -> claudette::model::ChatMessage {
        let row = serde_json::json!({
            "id": id, "workspace_id": "w", "chat_session_id": "cs", "role": role,
            "content": content, "created_at": "0",
        });
        serde_json::from_value(row).unwrap()
    }

    fn state() -> AppState {
        let mut s = AppState::default();
        let messages = vec![
            sent("1", ChatRole::User, "first"),
            sent("2", ChatRole::Assistant, "reply"),
            sent("3", ChatRole::User, "second"),
        ];
        s.transcripts.insert(
            "cs".into(),
            Transcript {
                messages,
                ..Default::default()
            },
        );
        s
    }

    #[test]
    fn a_bang_turns_the_draft_into_a_command_once() {
        let mut s = state();
        s.composer("cs").text = "ls".into();
        assert_eq!(take_command(&mut s, "cs"), None);
        s.composer("cs").text = "! git status ".into();
        assert_eq!(take_command(&mut s, "cs").as_deref(), Some("git status"));
        let c = s.composer("cs");
        assert!(c.text.is_empty() && !c.input.shell);
        c.text = "!  ".into();
        assert_eq!(take_command(&mut s, "cs").as_deref(), Some(""));
        assert!(s.composer("cs").input.shell, "an empty command stays open");
    }

    #[test]
    fn history_walks_messages_and_commands_and_returns_to_the_draft() {
        let mut s = state();
        s.composer("cs").text = "!pwd".into();
        take_command(&mut s, "cs");
        s.composer("cs").text = "draft".into();
        assert!(!recall(&mut s, "cs", false));
        let mut seen = Vec::new();
        for _ in 0..4 {
            assert!(recall(&mut s, "cs", true));
            let c = s.composer("cs");
            seen.push((c.text.clone(), c.input.shell));
        }
        let entry = |t: &str, shell| (t.to_string(), shell);
        assert_eq!(
            seen,
            [
                entry("pwd", true),
                entry("second", false),
                entry("first", false),
                entry("first", false)
            ]
        );
        for _ in 0..3 {
            assert!(recall(&mut s, "cs", false));
        }
        assert_eq!(s.composer("cs").text, "draft");
        assert!(!recall(&mut s, "cs", false));
    }

    #[test]
    fn ultrathink_is_a_whole_word_and_never_lowers_effort() {
        assert_eq!(ultrathink("é UltraThink!").next(), Some(3..13));
        assert_eq!(ultrathink("ultrathinking my_ultrathink").count(), 0);
        let raised = |e: Option<&str>| effort("please ultrathink", e.map(str::to_owned));
        assert_eq!(raised(None).as_deref(), Some("high"));
        assert_eq!(raised(Some("low")).as_deref(), Some("high"));
        assert_eq!(raised(Some("max")).as_deref(), Some("max"));
        assert_eq!(effort("think", None), None);
    }

    #[test]
    fn a_paste_token_is_deleted_whole() {
        let block = PastedBlock::new(1, "a\nb".into());
        let marker = block.marker().to_owned();
        let blocks = [block];
        let mut text = format!("é{marker}x");
        let end = 1 + marker.chars().count();
        assert_eq!(delete_token(&mut text.clone(), &blocks, 1, false), None);
        assert_eq!(delete_token(&mut text.clone(), &blocks, end, true), None);
        assert_eq!(delete_token(&mut text, &blocks, end, false), Some(1));
        assert_eq!(text, "éx");
    }
}
