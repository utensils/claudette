use claudette::agent::cyber_access;

/// The Daybreak preference saved in the Codex CLI, which chats follow until
/// the user chooses for them. `None` when it was never saved.
#[tauri::command]
pub async fn get_codex_daybreak_default() -> Option<bool> {
    cyber_access::codex_default()
}
