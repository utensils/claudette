//! Where a finished turn's calls go: between the messages they ran between
//! (chronological turn layout), by the number of
//! assistant messages the turn had sent before each.

use std::collections::HashMap;

use claudette::model::{ChatMessage, ChatRole, CompletedTurnData, TurnToolActivity};

use super::*;

/// `turns[turn].activities[from..to]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Calls {
    pub turn: usize,
    pub from: usize,
    pub to: usize,
}

impl Calls {
    fn of<'a>(&self, turns: &'a [CompletedTurnData]) -> &'a [TurnToolActivity] {
        turns
            .get(self.turn)
            .and_then(|t| t.activities.get(self.from..self.to))
            .unwrap_or_default()
    }

    pub fn has(&self, turns: &[CompletedTurnData], tool_use_id: &str) -> bool {
        self.of(turns).iter().any(|a| a.tool_use_id == tool_use_id)
    }

    /// Changes whenever the rows it draws would.
    pub fn signature(&self, turns: &[CompletedTurnData]) -> (usize, usize, usize) {
        let calls = self.of(turns);
        let size = |a: &TurnToolActivity| a.input_json.len() + a.result_text.len();
        (self.from, calls.len(), calls.iter().map(size).sum())
    }
}

/// The calls around one message.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Around {
    pub before: Option<Calls>,
    pub after: Option<Calls>,
}

/// The first message after what started the turn ending at `end`.
fn start(messages: &[ChatMessage], turn: &CompletedTurnData, lower: usize, end: usize) -> usize {
    let asked = |i: &usize| messages[*i].role == ChatRole::User;
    let nearest = (lower..=end).rev().find(asked);
    // A turn steered on its way holds more than one prompt.
    let first = (lower..=end)
        .rev()
        .filter(|i| messages[*i].role == ChatRole::Assistant)
        .take(turn.message_count.max(1) as usize)
        .last()
        .and_then(|i| (lower..=i).rev().find(asked));
    match (nearest, first) {
        (Some(a), Some(b)) => a.min(b) + 1,
        (Some(i), None) | (None, Some(i)) => i + 1,
        (None, None) => lower,
    }
}

/// What to draw around each message that has calls next to it.
pub fn place(messages: &[ChatMessage], turns: &[CompletedTurnData]) -> HashMap<usize, Around> {
    let index: HashMap<&str, usize> = messages
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id.as_str(), i))
        .collect();
    let mut out: HashMap<usize, Around> = HashMap::new();
    let mut lower = 0;
    for (t, turn) in turns.iter().enumerate() {
        let Some(&end) = index.get(turn.message_id.as_str()) else {
            continue;
        };
        let begin = start(messages, turn, lower.min(end), end);
        let asked = begin > 0 && messages[begin - 1].role == ChatRole::User;
        lower = end + 1;
        // The start of an unloaded turn is unknown: its calls stay last.
        let known = asked || begin > 0;
        let replies: Vec<usize> = (begin..=end)
            .filter(|i| messages[*i].role == ChatRole::Assistant)
            .collect();
        // The message a call precedes; `end + 1` follows them all.
        let at = |a: &TurnToolActivity| match a.assistant_message_ordinal {
            _ if !known => end + 1,
            0 => begin,
            n if n > 0 => replies.get(n as usize - 1).map_or(end + 1, |i| i + 1),
            _ => end + 1,
        };
        let acts = &turn.activities;
        let mut from = 0;
        while from < acts.len() {
            let pos = at(&acts[from]);
            let to = acts[from..]
                .iter()
                .position(|a| at(a) != pos)
                .map_or(acts.len(), |n| from + n);
            let calls = Calls { turn: t, from, to };
            if pos > end {
                out.entry(end).or_default().after = Some(calls);
            } else {
                out.entry(pos).or_default().before = Some(calls);
            }
            from = to;
        }
    }
    out
}

pub(super) fn show(ui: &mut Ui, rc: &RowCx, calls: Option<Calls>) {
    let Some(calls) = calls else { return };
    let acts = calls.of(&rc.transcript.turns);
    let items: Vec<tool_groups::Item> = acts.iter().map(|a| agents::saved(ui, rc, a)).collect();
    let turn = &rc.transcript.turns[calls.turn];
    let messages = if calls.to == turn.activities.len() {
        turn.message_count
    } else {
        0
    };
    let stop = tool_groups::show(
        ui,
        rc.t,
        rc.cs,
        &items,
        rc.mode,
        messages,
        |ui, i, place| {
            let a = &acts[i];
            activity(
                ui,
                rc,
                Activity {
                    key: &a.id,
                    tool_use_id: &a.tool_use_id,
                    name: &a.tool_name,
                    input: &a.input_json,
                    result: Some(&a.result_text),
                    nested: &a.agent_tool_calls_json,
                    thinking: &a.agent_thinking_blocks_json,
                    is_error: false,
                    running: false,
                    place,
                },
            );
        },
    );
    agents::stop(rc, stop);
}

#[cfg(test)]
mod tests {
    use super::super::tests::{msg, turn};
    use super::*;

    fn chat(roles: &str) -> Vec<ChatMessage> {
        let role = |c| match c {
            'u' => ChatRole::User,
            'a' => ChatRole::Assistant,
            _ => ChatRole::System,
        };
        let row = |(i, c)| msg(&format!("m{i}"), role(c), "text");
        roles.chars().enumerate().map(row).collect()
    }

    fn done(end: usize, replies: i32, ordinals: &[i32]) -> CompletedTurnData {
        let mut turn = turn(&format!("m{end}"), ordinals.len());
        turn.message_count = replies;
        for (a, n) in turn.activities.iter_mut().zip(ordinals) {
            a.assistant_message_ordinal = *n;
        }
        turn
    }

    /// `message: calls before | calls after`.
    fn placed(roles: &str, turns: &[CompletedTurnData]) -> Vec<String> {
        let map = place(&chat(roles), turns);
        let mut at: Vec<_> = map.into_iter().collect();
        at.sort_by_key(|(i, _)| *i);
        let part = |c: Option<Calls>| {
            c.map_or(String::new(), |c| {
                format!("{}[{}..{}]", c.turn, c.from, c.to)
            })
        };
        at.into_iter()
            .map(|(i, a)| format!("{i}: {}|{}", part(a.before), part(a.after)))
            .collect()
    }

    #[test]
    fn calls_stay_between_the_messages_they_ran_between() {
        let turns = [done(3, 3, &[0, 1, 1, 2, 3]), done(5, 1, &[0])];
        assert_eq!(
            placed("uaaaua", &turns),
            [
                "1: 0[0..1]|",
                "2: 0[1..3]|",
                "3: 0[3..4]|0[4..5]",
                "5: 1[0..1]|"
            ]
        );
    }

    #[test]
    fn a_compaction_in_the_turn_keeps_its_place() {
        assert_eq!(placed("ussa", &[done(3, 1, &[0])]), ["1: 0[0..1]|"]);
    }

    #[test]
    fn a_steered_turn_counts_from_its_first_prompt() {
        assert_eq!(
            placed("uaua", &[done(3, 2, &[0, 1])]),
            ["1: 0[0..1]|", "2: 0[1..2]|"]
        );
        // The turn before never counts, whatever the stored total says.
        assert_eq!(
            placed("uaua", &[done(1, 1, &[]), done(3, 9, &[0])]),
            ["3: 1[0..1]|"]
        );
    }

    #[test]
    fn turns_without_a_reply_or_a_loaded_prompt_keep_their_calls_last() {
        assert_eq!(placed("uu", &[done(0, 1, &[0])]), ["0: |0[0..1]"]);
        assert_eq!(placed("aaua", &[done(1, 4, &[1])]), ["1: |0[0..1]"]);
    }
}
