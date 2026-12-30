//! What a bot's session may do over the MCP bridge, and with the same things on
//! the `claudette` command line. The app asks this for every payload and every
//! command; it reads no database.

use serde_json::Value;

use crate::agent_mcp::protocol::BridgePayload;
use crate::bots::BotPermission;

/// The one factory tool a bot has. The app answers it before it asks
/// [`refusal`].
pub const REPORT_TOOL: &str = "report_submit";

/// How a bridge request of a bot's session is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// As in any other chat.
    Allowed,
    /// Allowed, but the answer is another one for bots.
    AnsweredDifferently,
    /// Only for a bot that may edit files.
    NeedsEditAccess,
    /// The owner answers it in the app.
    OwnerAnswers,
    Refused,
}

/// They would start work in the bot's session after its turn, or work anywhere
/// else.
const SCHEDULES: Rule = Rule::Refused;
const FACTORIES: Rule = Rule::Refused;
const DOCUMENT_CHANGES: Rule = Rule::NeedsEditAccess;

/// Every kind of request, with no catch-all: a new one does not compile until
/// somebody decides whether bots may use it.
fn rule(payload: &BridgePayload) -> Rule {
    match payload {
        BridgePayload::SendAttachment { .. }
        | BridgePayload::ReportAgentProgress { .. }
        // A bot's questions reach the owner.
        | BridgePayload::AskUser { .. }
        | BridgePayload::RequestReview { .. }
        | BridgePayload::PresentConclusion { .. }
        | BridgePayload::DocSearch(_)
        | BridgePayload::DocGuide
        | BridgePayload::DocGet(_)
        | BridgePayload::DocVersions(_)
        | BridgePayload::HookEvent { .. } => Rule::Allowed,
        BridgePayload::FactoryToolList => Rule::AnsweredDifferently,
        BridgePayload::DocCreate(_)
        | BridgePayload::DocEdit(_)
        | BridgePayload::DocReplace(_)
        | BridgePayload::DocUpdateMeta(_) => DOCUMENT_CHANGES,
        BridgePayload::ScheduleWakeup { .. }
        | BridgePayload::CronCreate { .. }
        | BridgePayload::CronList
        | BridgePayload::CronDelete { .. }
        | BridgePayload::Monitor { .. } => SCHEDULES,
        BridgePayload::FactoryTool { .. } | BridgePayload::ProposeFactory { .. } => FACTORIES,
        // Claudette Chat app-control tools belong exclusively to the ephemeral
        // Claudette Chat session, never to workspace or bot sessions.
        BridgePayload::AppChatToolList | BridgePayload::AppChatTool { .. } => Rule::Refused,
    }
}

/// Why a bot may not answer a prompt.
pub const OWNER_ANSWERS: &str = "a bot's session cannot answer prompts or clear attention via \
     CLI IPC, not even its own; the owner answers them in the app";

/// The same for a method of the app's command line socket. Only prompts,
/// schedules, factories and documents have a rule there: a bot with a shell
/// can still send to chats, stop and reset agents, and manage workspaces.
fn command_rule(method: &str) -> Rule {
    match method {
        "clear_attention"
        | "submit_agent_answer"
        | "submit_agent_approval"
        | "submit_plan_approval" => Rule::OwnerAnswers,
        "schedule_wakeup" => SCHEDULES,
        "doc.search" | "doc.decisions" => Rule::Allowed,
        // A new method of a group is refused until somebody decides.
        m if m.starts_with("routine.") => SCHEDULES,
        m if m.starts_with("factory_") => FACTORIES,
        m if m.starts_with("doc.") => DOCUMENT_CHANGES,
        _ => Rule::Allowed,
    }
}

/// Whether it matters for `payload` that a bot asks. If not, nobody needs to
/// look up whose session it is: hook events come for every tool call of every
/// chat.
pub fn differs_for_bots(payload: &BridgePayload) -> bool {
    rule(payload) != Rule::Allowed
}

/// [`differs_for_bots`] for a command line method.
pub fn command_differs_for_bots(method: &str) -> bool {
    command_rule(method) != Rule::Allowed
}

/// Whether a command line method answers a prompt or clears attention, which
/// agents of a factory may not do either.
pub fn answers_a_prompt(method: &str) -> bool {
    command_rule(method) == Rule::OwnerAnswers
}

/// Why a bot with `access` may not use the tool `payload` calls.
pub fn refusal(payload: &BridgePayload, access: BotPermission) -> Option<&'static str> {
    why_not(rule(payload), access)
}

/// Why a bot with `access` may not call this command line method.
pub fn command_refusal(method: &str, access: BotPermission) -> Option<&'static str> {
    why_not(command_rule(method), access)
}

fn why_not(rule: Rule, access: BotPermission) -> Option<&'static str> {
    match rule {
        Rule::OwnerAnswers => Some(OWNER_ANSWERS),
        Rule::Refused => Some("a bot's session cannot use this tool; finish with report_submit"),
        Rule::NeedsEditAccess if !may_edit(access) => {
            Some("this bot can search and read documents, but not create or change them")
        }
        Rule::NeedsEditAccess | Rule::AnsweredDifferently | Rule::Allowed => None,
    }
}

fn may_edit(access: BotPermission) -> bool {
    match access {
        BotPermission::Readonly | BotPermission::Review => false,
        BotPermission::Standard | BotPermission::Full => true,
    }
}

/// The tools a bot's session is offered: [`REPORT_TOOL`] alone.
pub fn report_tool_listing() -> Value {
    let tools = crate::agent_mcp::tools::factory::definitions();
    let report = tools.iter().filter(|t| t.name == REPORT_TOOL);
    Value::Array(report.map(|t| t.listing()).collect())
}

/// The `report` argument. Some models send the object as JSON text.
pub fn report_argument(mut arguments: Value) -> Value {
    let report = arguments
        .get_mut("report")
        .map(Value::take)
        .unwrap_or_default();
    match &report {
        Value::String(text) => serde_json::from_str(text).unwrap_or(report),
        _ => report,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const EVERY_ACCESS: [BotPermission; 4] = [
        BotPermission::Readonly,
        BotPermission::Review,
        BotPermission::Standard,
        BotPermission::Full,
    ];

    #[test]
    fn a_bots_session_is_offered_the_report_tool_and_no_other() {
        let listed = report_tool_listing();
        let tools = listed.as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], REPORT_TOOL);
        assert!(differs_for_bots(&BridgePayload::FactoryToolList));
    }

    #[test]
    fn a_bot_cannot_schedule_watch_or_start_work() {
        let refused = [
            BridgePayload::Monitor {
                task_id: "t".into(),
                until: None,
            },
            BridgePayload::ScheduleWakeup {
                delay_seconds: Some(60),
                fire_at: None,
                prompt: "p".into(),
                reason: None,
            },
            BridgePayload::CronCreate {
                name: None,
                cron_expr: "* * * * *".into(),
                prompt: "p".into(),
                recurring: true,
            },
            BridgePayload::CronList,
            BridgePayload::CronDelete { id: "c".into() },
            BridgePayload::ProposeFactory {
                arguments: Value::Null,
            },
            BridgePayload::FactoryTool {
                name: "run_spawn".into(),
                arguments: Value::Null,
            },
        ];
        for payload in &refused {
            assert!(differs_for_bots(payload), "{payload:?}");
            for access in EVERY_ACCESS {
                assert!(refusal(payload, access).is_some(), "{payload:?}");
            }
        }
        // Its questions still reach the owner.
        let question = BridgePayload::AskUser {
            questions: json!([]),
        };
        assert!(!differs_for_bots(&question));
        assert_eq!(refusal(&question, BotPermission::Readonly), None);
    }

    #[test]
    fn a_bot_without_edit_access_only_reads_documents() {
        use crate::agent_mcp::tools::documents::{DocUpdateMetaArgs, DocVersionsArgs};
        let writes = [
            BridgePayload::DocCreate(
                serde_json::from_value(json!({"title": "t", "html": "h"})).unwrap(),
            ),
            BridgePayload::DocEdit(
                serde_json::from_value(json!({
                    "id": "d", "base_version": 1, "edits": [], "change_summary": "c"
                }))
                .unwrap(),
            ),
            BridgePayload::DocReplace(
                serde_json::from_value(json!({
                    "id": "d", "base_version": 1, "html": "h", "change_summary": "c"
                }))
                .unwrap(),
            ),
            BridgePayload::DocUpdateMeta(DocUpdateMetaArgs::default()),
        ];
        let reads = [
            BridgePayload::DocSearch(serde_json::from_value(json!({})).unwrap()),
            BridgePayload::DocGuide,
            BridgePayload::DocGet(serde_json::from_value(json!({"id": "d"})).unwrap()),
            BridgePayload::DocVersions(DocVersionsArgs { id: "d".into() }),
        ];
        for access in [BotPermission::Readonly, BotPermission::Review] {
            for payload in &writes {
                // Whose session it is gets asked for a write.
                assert!(differs_for_bots(payload), "{payload:?}");
                assert!(refusal(payload, access).is_some(), "{payload:?}");
            }
            for payload in &reads {
                assert_eq!(refusal(payload, access), None, "{payload:?}");
            }
        }
        for access in [BotPermission::Standard, BotPermission::Full] {
            for payload in &writes {
                assert_eq!(refusal(payload, access), None);
            }
        }
    }

    #[test]
    fn the_command_line_refuses_what_the_tools_refuse() {
        let refused = [
            "schedule_wakeup",
            "routine.list",
            "routine.new",
            "factory_list",
        ];
        let answers = [
            "clear_attention",
            "submit_agent_answer",
            "submit_agent_approval",
            "submit_plan_approval",
        ];
        for access in EVERY_ACCESS {
            for method in answers {
                assert!(command_differs_for_bots(method) && answers_a_prompt(method));
                assert_eq!(command_refusal(method, access), Some(OWNER_ANSWERS));
            }
            for method in refused {
                assert!(command_differs_for_bots(method), "{method}");
                assert!(command_refusal(method, access).is_some(), "{method}");
            }
            for method in ["doc.publish", "doc.meta", "doc.new"] {
                let refused = command_refusal(method, access).is_some();
                assert!(command_differs_for_bots(method), "{method}");
                assert_eq!(refused, !may_edit(access), "{method}");
            }
            for method in ["doc.search", "doc.decisions", "send_chat_message"] {
                assert!(!command_differs_for_bots(method), "{method}");
                assert_eq!(command_refusal(method, access), None, "{method}");
            }
        }
    }

    #[test]
    fn a_report_sent_as_json_text_is_read() {
        let object = json!({"text": "fine"});
        let text = json!({"report": object.to_string()});
        assert_eq!(report_argument(text), object);
        assert_eq!(report_argument(json!({"report": object})), object);
        assert_eq!(report_argument(json!({"report": "plain"})), json!("plain"));
        assert_eq!(report_argument(json!({})), Value::Null);
    }

    /// The compiler asks about a new kind of request only as long as nothing
    /// answers for it.
    #[test]
    fn no_request_is_decided_by_a_catch_all() {
        let source = include_str!("bot_tools.rs");
        let start = source.find("fn rule(").unwrap();
        let body = &source[start..][..source[start..].find("\n}\n").unwrap()];
        assert!(
            !body.contains("_ =>") && !body.contains("matches!"),
            "{body}"
        );
    }
}
