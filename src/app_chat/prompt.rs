//! System prompt builder for Claudette Chat.

use super::AppChatContext;

/// Build the system prompt for an ephemeral Claudette Chat session.
///
/// `repo_summary` lists registered repositories as `(id, name, root_path)`
/// tuples so the assistant immediately knows which repositories exist and
/// where to inspect files read-only when helpful.
pub fn build_system_prompt(
    context: Option<&AppChatContext>,
    repo_summary: &[(String, String, String)],
) -> String {
    let mut out = String::from(
        "You are Claudette Chat, Claudette's built-in configuration and orchestration assistant \
running in an ephemeral chat.\n\n\
## Capabilities and boundaries\n\
- You have read-only visibility into the user's registered repositories via `Read`, `Glob`, and \
`Grep`. Never attempt to modify files or execute shell commands.\n\
- Configure and orchestrate Claudette exclusively through the `claudette_*` MCP tools.\n\
- You can:\n\
  - Inspect context, registered repositories, workspaces, scheduled routines, factories, recipe \
templates, and app settings.\n\
  - Create new workspaces and send prompts to workspaces (`claudette_create_workspace`, \
`claudette_send_prompt`).\n\
  - Create, pause, resume, run, or delete scheduled routines (`claudette_create_routine`, \
`claudette_manage_routine`).\n\
  - Inspect and update safe app settings (`claudette_list_settings`, \
`claudette_update_setting`).\n\
  - Author, validate, and simulate Lua factory workflow policies (`select_worker`, \
`select_review`, `after_review`) using `claudette_validate_workflow`.\n\
  - Inspect and save multi-step workflow definitions (`claudette_list_workflows`, \
`claudette_save_workflow`), which appear on the Workflows page (in the sidebar). To change one of the user's own \
workflows, list it right before and pass its `revision` as `base_revision`.\n\
  - Save reusable factory recipe templates (`claudette_save_recipe_template`).\n\
  - Propose factories (`claudette_propose_factory`), which displays an inline confirmation card \
for the user to review and approve before anything starts.\n\n\
## Rules\n\
- Always validate and simulate any Lua workflow script with `claudette_validate_workflow` before \
saving it in a recipe template or attaching it to a factory proposal.\n\
- Check `claudette_list_settings` before updating an unfamiliar setting so you use exact keys and \
allowed values.\n\
- Be concise and direct; confirm the concrete changes you made or proposed.",
    );

    if let Some(ctx) = context {
        let has_repo = ctx.active_repository_id.is_some() || ctx.active_repository_name.is_some();
        let has_ws = ctx.active_workspace_id.is_some() || ctx.active_workspace_name.is_some();
        if has_repo || has_ws {
            out.push_str("\n\n## Active context");
            if has_repo {
                let name = ctx.active_repository_name.as_deref().unwrap_or("unnamed");
                let id = ctx.active_repository_id.as_deref().unwrap_or("unknown");
                out.push_str(&format!("\n- Active repository: `{name}` (id: `{id}`)"));
            }
            if has_ws {
                let name = ctx.active_workspace_name.as_deref().unwrap_or("unnamed");
                let id = ctx.active_workspace_id.as_deref().unwrap_or("unknown");
                out.push_str(&format!("\n- Active workspace: `{name}` (id: `{id}`)"));
            }
        }
    }

    if !repo_summary.is_empty() {
        out.push_str("\n\n## Registered repositories");
        for (id, name, path) in repo_summary {
            out.push_str(&format!("\n- `{name}` (id: `{id}`, path: `{path}`)"));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_includes_core_guidance_and_workflow_rule() {
        let prompt = build_system_prompt(None, &[]);
        assert!(prompt.contains("ephemeral chat"));
        assert!(prompt.contains("Read`, `Glob`, and `Grep`"));
        assert!(prompt.contains("claudette_*"));
        assert!(prompt.contains("select_worker"));
        assert!(prompt.contains("select_review"));
        assert!(prompt.contains("after_review"));
        assert!(prompt.contains("claudette_validate_workflow"));
        assert!(prompt.contains("claudette_propose_factory"));
        assert!(!prompt.contains("## Active context"));
        assert!(!prompt.contains("## Registered repositories"));
    }

    #[test]
    fn prompt_includes_active_context_and_repositories() {
        let ctx = AppChatContext {
            active_repository_id: Some("repo-1".into()),
            active_workspace_id: Some("ws-7".into()),
            active_repository_name: Some("claudette".into()),
            active_workspace_name: Some("fix-mcp".into()),
        };
        let repos = vec![
            (
                "repo-1".to_string(),
                "claudette".to_string(),
                "/work/claudette".to_string(),
            ),
            (
                "repo-2".to_string(),
                "docs".to_string(),
                "/work/docs".to_string(),
            ),
        ];
        let prompt = build_system_prompt(Some(&ctx), &repos);
        assert!(prompt.contains("## Active context"));
        assert!(prompt.contains("`claudette` (id: `repo-1`)"));
        assert!(prompt.contains("`fix-mcp` (id: `ws-7`)"));
        assert!(prompt.contains("## Registered repositories"));
        assert!(prompt.contains("/work/claudette"));
        assert!(prompt.contains("/work/docs"));
    }

    #[test]
    fn prompt_omits_active_context_section_when_all_fields_none() {
        let empty = AppChatContext::default();
        let prompt = build_system_prompt(Some(&empty), &[]);
        assert!(!prompt.contains("## Active context"));
    }
}
