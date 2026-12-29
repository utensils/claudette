use tauri::State;

use claudette::code_excerpt::{CodeExcerptRequest, read_code_excerpt};
use claudette::model::code_excerpt::CodeExcerpt;

use crate::state::AppState;

use super::workspace_ops::resolve_worktree_path;

/// Read lines `from..=to` of a workspace file at `commit` (HEAD when absent)
/// and report whether they differ at HEAD; `diff_from` adds the diff from
/// that commit. Validation and git access live in
/// `claudette::code_excerpt`. Typed failures arrive as strings prefixed
/// `CODE_EXCERPT_<KIND>:`.
#[tauri::command]
pub async fn read_workspace_code_excerpt(
    workspace_id: String,
    relative_path: String,
    commit: Option<String>,
    from: u32,
    to: u32,
    diff_from: Option<String>,
    state: State<'_, AppState>,
) -> Result<CodeExcerpt, String> {
    let worktree_path = resolve_worktree_path(&workspace_id, &state)?;
    read_code_excerpt(
        &worktree_path,
        &CodeExcerptRequest {
            relative_path: &relative_path,
            commit: commit.as_deref(),
            from,
            to,
            diff_from: diff_from.as_deref(),
        },
    )
    .await
    .map_err(|e| e.to_string())
}
