//! The factory methods of the CLI IPC socket (`claudette factory …`): every
//! factory method and the setup and proposal methods, run by
//! `backend::factory::live::ipc`.
//!
//! Errors carry `{code, message}` in `error.data` and the message in
//! `error.message`, the shape the CLI expects (`claudette factory
//! --json` prints the data).

use claudette::rpc::RpcResponse;
use serde_json::Value;

use super::ipc::Ctx;
use crate::backend::factory::live;

/// Every factory method this server accepts (advertised in `capabilities`).
pub const METHODS: &[&str] = &[
    "factory_list",
    "factory_get",
    "factory_status",
    "factory_create",
    "factory_update_settings",
    "factory_pause",
    "factory_resume",
    "factory_complete",
    "factory_archive",
    "factory_task_create",
    "factory_task_update",
    "factory_task_move",
    "factory_task_block",
    "factory_task_restart",
    "factory_task_link",
    "factory_backlog_reorder",
    "factory_run_spawn",
    "factory_run_resume",
    "factory_run_stop",
    "factory_review_spawn",
    "factory_run_report",
    "factory_runs",
    "factory_roles",
    "factory_decision_record",
    "factory_owner_action_add",
    "factory_owner_action_complete",
    "factory_lesson_record",
    "factory_events",
    "factory_usage",
    "factory_task_request_changes",
    "factory_insights",
    "factory_overview",
    "factory_run_nudge",
    "factory_describe_review_loop",
    "factory_review_loop_answer",
    "factory_review_loop_override",
    "factory_task_review_rounds",
    "factory_get_overview",
    "factory_task_story",
    "factory_portfolio",
    "factory_link_pr",
    // `start.rs`
    "factory_validate_setup",
    "factory_setup_estimate",
    // `proposals.rs`
    "factory_proposal_get",
    "factory_proposal_list",
    "factory_proposal_dismiss",
    "factory_proposal_clear_refusal",
];

/// Run factory `method` and build the full response; `None` when it is not
/// a factory method.
pub async fn respond(ctx: &Ctx, id: Value, method: &str, p: &Value) -> Option<RpcResponse> {
    if !METHODS.contains(&method) {
        return None;
    }
    let result = live::ipc::dispatch(&ctx.worker, method, p).await?;
    Some(live::ipc::rpc_response(id, result))
}

/// Run factory `method`, the error as `code: message`; `None` when it is
/// not a factory method.
pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    if !METHODS.contains(&method) {
        return None;
    }
    let result = live::ipc::dispatch(&ctx.worker, method, p).await?;
    Some(result.map_err(|e| e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_match_the_desktop_factory_ipc() {
        let mut ours: Vec<&str> = live::ipc::METHODS.to_vec();
        ours.extend(live::start::ipc_methods().copied());
        let mut listed = METHODS.to_vec();
        ours.sort_unstable();
        listed.sort_unstable();
        assert_eq!(ours, listed);

        use crate::contract_tests::{FACTORY_IPC_METHODS, names};
        for name in names(FACTORY_IPC_METHODS) {
            assert!(METHODS.contains(&name), "{name} is not served");
        }
    }
}
