//! Who did what, carried into a fork (#1461).
//!
//! A fork copies messages under new ids and with new times, and one chat of
//! it holds what several chats of the source did. So the rows of
//! `chat_attributions` are copied to the new ids, and which of the agent's
//! messages answer someone else, which the source tells by chat and time, is
//! decided on the source and marked on the copy.
//!
//! The copies name only new ids. The source's claims are not touched, so a
//! sender's retry there is answered as before, and a claim whose message is
//! not written yet stays with the source alone.

use std::collections::{BTreeSet, HashSet};

use super::owners_words::NotTheOwners;
use crate::db::Database;
use crate::model::{ChatMessage, ChatRole};

/// What a fork needs to copy `messages` without passing off anything in them
/// as the owner's.
#[derive(Debug)]
pub struct CarryOver {
    marked: HashSet<String>,
}

impl CarryOver {
    /// Read it from the source, before anything is copied, and give the
    /// fork's chat the answers and verdicts of others that came before
    /// `last_message_id`. `messages`: what will be copied, in order, from any
    /// of the source's chats.
    ///
    /// Renames stay behind: a fork does not take over the title.
    pub fn begin(
        db: &Database,
        messages: &[ChatMessage],
        last_message_id: &str,
        fork_chat_session_id: &str,
    ) -> rusqlite::Result<Self> {
        let chats: BTreeSet<&str> = messages
            .iter()
            .map(|m| m.chat_session_id.as_str())
            .collect();
        let mut marked = HashSet::new();
        for chat in chats {
            let of_chat = || messages.iter().filter(|m| m.chat_session_id == chat);
            let left_out = NotTheOwners::in_chat(db, chat, of_chat())?.messages;
            let app_sent = db.app_sent_message_ids(chat)?;
            marked.extend(
                of_chat()
                    .filter(|m| {
                        app_sent.contains(&m.id)
                            || (m.role == ChatRole::Assistant && left_out.contains(&m.id))
                    })
                    .map(|m| m.id.clone()),
            );
            db.copy_tool_attributions(chat, fork_chat_session_id, last_message_id)?;
        }
        Ok(Self { marked })
    }

    /// Save `copied`, the fork's copy of `source_id`, after its author, so
    /// that it never exists without one.
    pub fn insert(
        &self,
        db: &Database,
        source_id: &str,
        copied: &ChatMessage,
    ) -> rusqlite::Result<()> {
        db.copy_message_attribution(source_id, &copied.id, &copied.chat_session_id)?;
        if self.marked.contains(source_id) {
            db.insert_app_sent_message(copied)
        } else {
            db.insert_chat_message(copied)
        }
    }
}

#[cfg(test)]
mod tests;
