//! Agent calls among a turn's tool calls: their cards, groups and Stop.
use claudette::model::TurnToolActivity;
use egui::Ui;

use super::{Activity, RowCx, footer, tool_groups};
use crate::state::ToolCall;
use crate::views::chat::subagents::{self, Call};
use crate::views::chat::tool_chip;

fn item<'a>(ui: &Ui, rc: &RowCx, call: Call<'a>) -> tool_groups::Item<'a> {
    let agent = subagents::is_subagent_tool(call.name);
    tool_groups::Item {
        tool_use_id: call.id,
        name: call.name,
        reveal: if agent {
            subagents::matches(ui, rc.agents, rc.cs, &call)
        } else {
            tool_chip::matches(call.name, call.input)
        },
        agent: agent.then(|| subagents::brief(ui, rc.agents, rc.cs, &call)),
    }
}

pub(super) fn saved<'a>(ui: &Ui, rc: &RowCx, a: &'a TurnToolActivity) -> tool_groups::Item<'a> {
    let call = Call {
        id: &a.tool_use_id,
        name: &a.tool_name,
        input: &a.input_json,
        result: Some(&a.result_text),
        nested: &a.agent_tool_calls_json,
        thinking: &a.agent_thinking_blocks_json,
        live: false,
    };
    item(ui, rc, call)
}

pub(super) fn live<'a>(ui: &Ui, rc: &RowCx, tool: &'a ToolCall) -> tool_groups::Item<'a> {
    let call = Call {
        id: &tool.id,
        name: &tool.name,
        input: &tool.input,
        result: tool.result.as_deref(),
        nested: "",
        thinking: "",
        live: true,
    };
    item(ui, rc, call)
}

pub(super) fn card(ui: &mut Ui, rc: &RowCx, a: &Activity) {
    let call = Call {
        id: a.tool_use_id,
        name: a.name,
        input: a.input,
        result: a.result,
        nested: a.nested,
        thinking: a.thinking,
        live: a.running,
    };
    let task = subagents::subagent_card(ui, rc.t, rc.agents, rc.cs, &call, a.place);
    stop(rc, task.into_iter().collect());
}

pub(super) fn stop(rc: &RowCx, tasks: Vec<String>) {
    if !tasks.is_empty() {
        rc.intent.set(Some(footer::Intent::Stop(tasks)));
    }
}
