//! Files and conclusions displayed with chat messages. Agent uploads are anchored in the DB
//! to a user row but follow the first reply to that prompt on screen.
use claudette::model::{AgentConclusion, AttachmentMeta, AttachmentOrigin, ChatMessage, ChatRole};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct Gallery {
    revision: u64,
    by_row: HashMap<String, Vec<AttachmentMeta>>,
    conclusions: HashMap<String, Vec<AgentConclusion>>,
}

impl Gallery {
    pub fn at(&self, id: &str) -> &[AttachmentMeta] {
        self.by_row.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn append(&mut self, files: Vec<AttachmentMeta>) {
        for file in files {
            let row = self.by_row.entry(file.message_id.clone()).or_default();
            if !row.iter().any(|item| item.id == file.id) {
                row.push(file);
                self.revision = self.revision.wrapping_add(1);
            }
        }
    }

    pub fn conclusions_at(&self, id: &str) -> &[AgentConclusion] {
        self.conclusions
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    // While the turn runs only its user message is persisted. The next
    // history load moves the card under the reply, keeping the DB anchor.
    pub fn present(&mut self, card: AgentConclusion) {
        let Some(anchor) = card.message_id.as_ref() else {
            return;
        };
        if self.conclusions.values().flatten().any(|c| c.id == card.id) {
            return;
        }
        self.conclusions
            .entry(anchor.clone())
            .or_default()
            .push(card);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Route once when paging, never scan attachments while scrolling.
    pub fn page(
        &mut self,
        messages: &[ChatMessage],
        mut files: Vec<AttachmentMeta>,
        mut cards: Vec<AgentConclusion>,
        prepend: bool,
    ) {
        if prepend {
            for msg in messages {
                if let Some(items) = self.by_row.remove(&msg.id) {
                    files.extend(items);
                }
                if let Some(items) = self.conclusions.remove(&msg.id) {
                    cards.extend(items);
                }
            }
        }
        self.revision = self.revision.wrapping_add(1);
        self.by_row.clear();
        self.conclusions.clear();
        if files.is_empty() && cards.is_empty() {
            return;
        }
        let mut routes = HashMap::new();
        let mut next = None;
        for m in messages.iter().rev() {
            match m.role {
                ChatRole::Assistant => next = Some(m.id.as_str()),
                ChatRole::User => {
                    routes.insert(m.id.as_str(), next);
                }
                ChatRole::System => {}
            }
        }
        let carry = messages
            .iter()
            .find(|m| m.role != ChatRole::System)
            .filter(|m| m.role == ChatRole::Assistant)
            .map(|m| m.id.as_str());
        let target = |anchor: &str| routes.get(anchor).copied().unwrap_or(carry);
        let mut seen = HashSet::new();
        for card in cards {
            if let Some(anchor) = card.message_id.as_deref()
                && seen.insert(card.id.clone())
            {
                let row = target(anchor).unwrap_or(anchor);
                self.conclusions
                    .entry(row.to_owned())
                    .or_default()
                    .push(card);
            }
        }
        seen.clear();
        for file in files {
            if !seen.insert(file.id.clone()) {
                continue;
            }
            let target = match file.origin {
                AttachmentOrigin::User => &file.message_id,
                AttachmentOrigin::Agent => target(&file.message_id).unwrap_or(&file.message_id),
            };
            self.by_row
                .entry(target.to_string())
                .or_default()
                .push(file);
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}
