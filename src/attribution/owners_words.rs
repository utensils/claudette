//! Which part of a chat may be quoted as the owner's conversation (D101).

use std::collections::HashSet;

use crate::db::{AttributionRow, Database};
use crate::model::{ChatMessage, ChatRole};

/// What in a chat does not count as the owner's conversation.
#[derive(Debug, Default)]
pub struct NotTheOwners {
    /// The user messages someone else wrote or the app sent by itself, and
    /// the agent's after one, or after someone else's answer or verdict,
    /// until the owner next writes.
    pub messages: HashSet<String>,
    /// Someone else ever wrote, answered, decided or renamed in the chat, or
    /// the app sent something: its title may be made from that.
    pub anyone_else: bool,
}

impl NotTheOwners {
    /// For `messages`, the first ones of the chat or all of them, in order.
    /// Read them before calling this: an author is recorded before its
    /// message, so none can be missing here.
    pub fn in_chat<'m>(
        db: &Database,
        chat_session_id: &str,
        messages: impl IntoIterator<Item = &'m ChatMessage>,
    ) -> rusqlite::Result<Self> {
        // Everything done in the chat by anyone but the owner, over its
        // whole history: messages, answers, verdicts and renames.
        let theirs: Vec<_> = db
            .chat_attributions_with_time(chat_session_id)?
            .into_iter()
            .filter(|(_, row)| !super::is_the_owners(row))
            .collect();
        let app_sent = db.app_sent_message_ids(chat_session_id)?;
        Ok(Self {
            messages: left_out(messages, &theirs, &app_sent),
            anyone_else: !theirs.is_empty() || !app_sent.is_empty(),
        })
    }
}

/// [`NotTheOwners::messages`], given what others did in the chat (`theirs`,
/// with its time) and what is marked as not the owner's (`app_sent`). A mark
/// on the agent's message, which only a fork sets ([`super::carry_over`]),
/// counts like an answer just before it. Times are the database's, to the
/// second; a tie leaves the row out.
fn left_out<'m>(
    messages: impl IntoIterator<Item = &'m ChatMessage>,
    theirs: &[(String, AttributionRow)],
    app_sent: &HashSet<String>,
) -> HashSet<String> {
    let written: HashSet<&str> = theirs
        .iter()
        .filter_map(|(_, row)| row.message_id.as_deref())
        .collect();
    let decided: Vec<&str> = theirs
        .iter()
        .filter(|(_, row)| row.message_id.is_none() && row.action != "rename")
        .map(|(at, _)| at.as_str())
        .collect();
    let mut out = HashSet::new();
    let mut their_turn = false;
    let mut turn_began = "";
    for m in messages {
        match m.role {
            ChatRole::User => {
                their_turn = written.contains(m.id.as_str()) || app_sent.contains(&m.id);
                turn_began = &m.created_at;
            }
            ChatRole::Assistant => {
                their_turn |= app_sent.contains(&m.id)
                    || decided
                        .iter()
                        .any(|at| *at >= turn_began && *at <= m.created_at.as_str());
            }
            ChatRole::System => continue,
        }
        if their_turn {
            out.insert(m.id.clone());
        }
    }
    out
}
