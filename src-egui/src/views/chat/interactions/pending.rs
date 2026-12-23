//! The pending prompts as the transcript draws them. The rows are drawn from
//! a shared borrow, so the forms are copied out, edited by the cards and
//! written back with the replies once the scroll area has ended.
use super::*;
use crate::state::{Action, AppState};

struct Card {
    prompt: PromptInfo,
    form: PromptForm,
    /// A subagent's own request is headed by its assignment.
    worker: Option<String>,
    /// A reviewer asking to post: shown as Claude's command approval.
    review_command: bool,
}

#[derive(Default)]
pub(in crate::views::chat) struct Pending {
    cards: Vec<Card>,
    replies: Vec<(String, Reply)>,
}

impl Pending {
    pub fn collect(s: &AppState, cs: &str) -> Self {
        let mut cards: Vec<Card> = s
            .agents
            .prompts
            .get(cs)
            .into_iter()
            .flatten()
            .map(|p| {
                let id = p.info.input.get("subagent_run_id").and_then(Value::as_str);
                let worker = id.map(|id| {
                    s.agents
                        .subagents
                        .get(cs)
                        .into_iter()
                        .flatten()
                        .find(|run| {
                            let native = &run.native;
                            native.run_id == id || native.tool_use_id.as_deref() == Some(id)
                        })
                        .and_then(|run| run.native.assignment.clone())
                        .unwrap_or_else(|| id.to_owned())
                });
                let form = s.agents.forms.get(&p.info.tool_use_id);
                let review_command = p.info.tool_name == "Bash"
                    && crate::project::reviews_pull_request(s, &p.workspace_id);
                Card {
                    review_command,
                    prompt: p.info.clone(),
                    form: form.cloned().unwrap_or_default(),
                    worker,
                }
            })
            .collect();
        // Subagents first, then the question, the plan and the approval.
        cards.sort_by_key(|c| {
            let kind = match c.prompt.kind {
                PromptKind::Question => 1,
                PromptKind::Plan => 2,
                PromptKind::Permission => 3,
            };
            if c.worker.is_some() { 0 } else { kind }
        });
        Self {
            cards,
            replies: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// The turn itself is waiting on the user, so its timer is hidden.
    pub fn blocks_turn(&self) -> bool {
        self.cards.iter().any(|c| c.worker.is_none())
    }

    pub fn show(&mut self, ui: &mut Ui, t: &ThemeTokens, cs: &str) {
        ui.spacing_mut().item_spacing = vec2(0., 2.);
        for c in &mut self.cards {
            if let Some(worker) = &c.worker {
                wrapped(ui, worker, sans(14., Weight::Bold), t.c.text_primary);
            }
            if let Some(reply) = card(ui, t, cs, &c.prompt, c.review_command, &mut c.form) {
                self.replies.push((c.prompt.tool_use_id.clone(), reply));
            }
        }
    }

    /// Keep what was typed, then send what was decided.
    pub fn finish(self, s: &mut AppState, cs: &str) {
        for c in self.cards {
            s.agents.forms.insert(c.prompt.tool_use_id, c.form);
        }
        for (tool_use_id, reply) in self.replies {
            s.act(Action::Reply {
                chat_session_id: cs.to_string(),
                tool_use_id,
                reply,
            });
        }
    }
}
