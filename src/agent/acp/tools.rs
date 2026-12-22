//! ACP / Antigravity tool-name and tool-input normalization.
//!
//! Maps Antigravity's native tool names (`update_steps`, `invoke_subagent`,
//! `run_workflow`, `ask_question`, `edit_file`, `write_file`, `read_file`,
//! `search_web`, `run_command`, `mcp_<server>_<tool>`) and ACP `diff` content
//! blocks onto the canonical shapes Claudette's chat transcript, task tracker,
//! edit summaries, MCP groups, and subagent cards render as first-class UI.

use serde_json::{Value, json};

/// Normalize an Antigravity single-underscore MCP tool name
/// (`mcp_<server>_<tool>`) into Claudette's canonical `mcp__<server>__<tool>`
/// format so MCP grouping, connector glyphs, and error supervision work
/// identically across Claude and Antigravity.
pub fn normalize_acp_mcp_tool_name(name: &str, known_mcp_servers: &[String]) -> Option<String> {
    if name.starts_with("mcp__") {
        return Some(name.to_string());
    }
    let rest = name.strip_prefix("mcp_")?;
    if rest.is_empty() {
        return None;
    }

    // Prefer exact longest match against configured MCP server names so
    // servers containing underscores (e.g. `my_server`) split accurately.
    let mut best_server: Option<&str> = None;
    for server in known_mcp_servers {
        let server = server.trim();
        if server.is_empty() {
            continue;
        }
        if let Some(after) = rest.strip_prefix(server)
            && let Some(tool) = after.strip_prefix('_')
            && !tool.is_empty()
            && best_server.is_none_or(|prev| server.len() > prev.len())
        {
            best_server = Some(server);
        }
    }
    if let Some(server) = best_server {
        let tool = &rest[server.len() + 1..];
        return Some(format!("mcp__{server}__{tool}"));
    }

    // Fallback for user-configured Antigravity MCP servers not present in
    // Claudette's config (e.g. `mcp_context7_query-docs`): split on first `_`.
    let (server, tool) = rest.split_once('_')?;
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some(format!("mcp__{server}__{tool}"))
}

/// Extract configured MCP server names from Claudette's `--mcp-config` JSON.
pub fn mcp_server_names_from_claude_config(mcp_config: Option<&str>) -> Vec<String> {
    let Some(raw) = mcp_config else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(servers) = parsed
        .get("mcpServers")
        .or_else(|| parsed.get("mcp_servers"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    servers.keys().cloned().collect()
}

/// Resolve an ACP `tool_call` / `tool_call_update` payload into Claudette's
/// canonical tool name. Inspects explicit Antigravity tool names and MCP
/// prefixes *before* falling back to coarse ACP `kind` buckets so `write_file`
/// stays `Write`, `search_web` stays `WebSearch`, `update_steps` maps to
/// `TodoWrite`, and `invoke_subagent` maps to `Agent`.
pub fn resolve_acp_tool_name_with_mcp(
    update: &Value,
    previous: Option<&str>,
    known_mcp_servers: &[String],
) -> String {
    if let Some(raw_name) = update
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if raw_name == "call_mcp_tool"
            && let Some(mcp_name) = resolve_lazy_mcp_tool_name(update)
        {
            return mcp_name;
        }
        if let Some(mapped) = map_known_antigravity_tool_name(raw_name, update) {
            return mapped.to_string();
        }
        if let Some(mcp_name) = normalize_acp_mcp_tool_name(raw_name, known_mcp_servers) {
            return mcp_name;
        }
    }

    if previous == Some("call_mcp_tool")
        && let Some(mcp_name) = resolve_lazy_mcp_tool_name(update)
    {
        return mcp_name;
    }

    if let Some(prev) = previous.filter(|s| !s.trim().is_empty()) {
        // Allow an `Edit` to stay `Edit`/`MultiEdit` or `Write` to stay `Write`
        // across follow-up `tool_call_update` frames that omit `name`.
        return prev.to_string();
    }

    match update.get("kind").and_then(Value::as_str) {
        Some("execute") => return "Bash".to_string(),
        Some("read") => return "Read".to_string(),
        Some("edit") => return "Edit".to_string(),
        Some("search") => return "Grep".to_string(),
        Some("fetch") => return "WebFetch".to_string(),
        _ => {}
    }

    update
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            update
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| update.get("kind").and_then(Value::as_str))
        .unwrap_or("tool")
        .to_string()
}

fn map_known_antigravity_tool_name(raw_name: &str, update: &Value) -> Option<&'static str> {
    match raw_name {
        "update_steps" => Some("TodoWrite"),
        "invoke_subagent" => Some("Agent"),
        "run_workflow" => Some("Workflow"),
        "ask_question" => Some("AskUserQuestion"),
        "write_file" => Some("Write"),
        "read_file" => Some("Read"),
        "search_web" => Some("WebSearch"),
        "run_command" => Some("Bash"),
        "edit_file" => {
            let has_multi_edits = update
                .get("rawInput")
                .and_then(|r| r.get("Edits"))
                .and_then(Value::as_array)
                .is_some_and(|arr| !arr.is_empty());
            if has_multi_edits {
                Some("MultiEdit")
            } else {
                Some("Edit")
            }
        }
        _ => None,
    }
}

/// Normalize ACP `rawInput` and `diff` content blocks into shapes Claudette's
/// `ToolActivityRow`, `useTaskTracker`, `EditChangeSummary`, `AgentToolCallGroup`,
/// and `WorkflowCard` render cleanly.
pub fn normalize_acp_tool_input_for_tool(
    update: &Value,
    resolved_tool_name: &str,
) -> Option<Value> {
    // 1. Native ACP `diff` content block (often arrives on `tool_call_update`).
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        for block in content {
            if block.get("type").and_then(Value::as_str) == Some("diff")
                && let Some(path) = block.get("path").and_then(Value::as_str)
            {
                let old_text = block
                    .get("oldText")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let new_text = block
                    .get("newText")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if resolved_tool_name == "Write" && old_text.is_empty() {
                    return Some(json!({
                        "file_path": path,
                        "content": new_text,
                    }));
                }
                return Some(json!({
                    "file_path": path,
                    "old_string": old_text,
                    "new_string": new_text,
                }));
            }
        }
    }

    let raw_input = update.get("rawInput")?;
    let Some(obj) = raw_input.as_object() else {
        return Some(raw_input.clone());
    };

    if (resolved_tool_name.starts_with("mcp__") || resolved_tool_name == "call_mcp_tool")
        && is_lazy_mcp_envelope(obj)
    {
        let unwrapped = obj
            .get("Arguments")
            .or_else(|| obj.get("arguments"))
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}));
        return Some(unwrapped);
    }

    match resolved_tool_name {
        "TodoWrite" => {
            if let Some(steps) = obj.get("steps").and_then(Value::as_array) {
                let todos: Vec<Value> = steps
                    .iter()
                    .filter_map(|step| {
                        let title = step.get("title").and_then(Value::as_str)?.trim();
                        if title.is_empty() {
                            return None;
                        }
                        let raw_status = step
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("pending");
                        let status = match raw_status {
                            "done" | "completed" => "completed",
                            "in_progress" => "in_progress",
                            "skipped" | "failed" | "cancelled" | "canceled" => "cancelled",
                            _ => "pending",
                        };
                        Some(json!({
                            "content": title,
                            "status": status,
                        }))
                    })
                    .collect();
                return Some(json!({ "todos": todos }));
            }
        }
        "Agent" => {
            let role = first_string_field(obj, &["Role", "role", "description"]);
            let prompt = first_string_field(obj, &["Prompt", "prompt"]);
            let subagent_type = first_string_field(obj, &["TypeName", "subagent_type", "type"]);
            let model = first_string_field(obj, &["Model", "model"]);
            let description = role.or_else(|| {
                prompt
                    .as_deref()
                    .and_then(|p| p.lines().find(|l| !l.trim().is_empty()))
                    .map(|l| l.trim().chars().take(80).collect())
            });
            let mut normalized = serde_json::Map::new();
            if let Some(d) = description {
                normalized.insert("description".to_string(), Value::String(d));
            }
            if let Some(p) = prompt {
                normalized.insert("prompt".to_string(), Value::String(p));
            }
            if let Some(t) = subagent_type {
                normalized.insert("subagent_type".to_string(), Value::String(t));
            }
            if let Some(m) = model.filter(|m| m != "inherit") {
                normalized.insert("model".to_string(), Value::String(m));
            }
            if !normalized.is_empty() {
                return Some(Value::Object(normalized));
            }
        }
        "Workflow" => {
            let description = first_string_field(obj, &["Description", "description"]);
            let script_path = first_string_field(obj, &["ScriptPath", "script_path"]);
            let name = description
                .clone()
                .or_else(|| {
                    script_path
                        .as_deref()
                        .and_then(|p| p.rsplit(['/', '\\']).next())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "Workflow".to_string());
            let mut normalized = serde_json::Map::new();
            normalized.insert("name".to_string(), Value::String(name));
            if let Some(d) = description {
                normalized.insert("description".to_string(), Value::String(d));
            }
            if let Some(sp) = script_path {
                normalized.insert("script_path".to_string(), Value::String(sp));
            }
            return Some(Value::Object(normalized));
        }
        "AskUserQuestion" => {
            if let Some(questions) = obj.get("questions").and_then(Value::as_array) {
                let mapped: Vec<Value> = questions
                    .iter()
                    .filter_map(|q| {
                        let q_obj = q.as_object()?;
                        let question = q_obj.get("question").and_then(Value::as_str)?;
                        let options = q_obj
                            .get("options")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        let multi = q_obj
                            .get("is_multi_select")
                            .or_else(|| q_obj.get("multiSelect"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        Some(json!({
                            "question": question,
                            "options": options,
                            "multiSelect": multi,
                        }))
                    })
                    .collect();
                if !mapped.is_empty() {
                    return Some(json!({ "questions": mapped }));
                }
            }
        }
        "Write" => {
            let file_path = first_string_field(
                obj,
                &["Path", "file_path", "filePath", "TargetFile", "path"],
            );
            let content = obj
                .get("Content")
                .or_else(|| obj.get("content"))
                .and_then(Value::as_str);
            if let Some(path) = file_path {
                let mut normalized = serde_json::Map::new();
                normalized.insert("file_path".to_string(), Value::String(path));
                if let Some(c) = content {
                    normalized.insert("content".to_string(), Value::String(c.to_string()));
                }
                return Some(Value::Object(normalized));
            }
        }
        "MultiEdit" => {
            let file_path = first_string_field(
                obj,
                &["Path", "file_path", "filePath", "TargetFile", "path"],
            );
            if let (Some(path), Some(raw_edits)) =
                (file_path, obj.get("Edits").and_then(Value::as_array))
            {
                let edits: Vec<Value> = raw_edits
                    .iter()
                    .filter_map(|e| {
                        let eo = e.as_object()?;
                        let old_s = eo
                            .get("Target")
                            .or_else(|| eo.get("old_string"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let new_s = eo
                            .get("Replacement")
                            .or_else(|| eo.get("new_string"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        Some(json!({
                            "old_string": old_s,
                            "new_string": new_s,
                        }))
                    })
                    .collect();
                return Some(json!({
                    "file_path": path,
                    "edits": edits,
                }));
            }
        }
        "Edit" => {
            let file_path = first_string_field(
                obj,
                &["Path", "file_path", "filePath", "TargetFile", "path"],
            );
            let old_s = obj
                .get("Target")
                .or_else(|| obj.get("old_string"))
                .or_else(|| obj.get("old_str"))
                .and_then(Value::as_str);
            let new_s = obj
                .get("Replacement")
                .or_else(|| obj.get("new_string"))
                .or_else(|| obj.get("new_str"))
                .and_then(Value::as_str);
            if let Some(path) = file_path
                && (old_s.is_some() || new_s.is_some())
            {
                return Some(json!({
                    "file_path": path,
                    "old_string": old_s.unwrap_or_default(),
                    "new_string": new_s.unwrap_or_default(),
                }));
            }
        }
        "WebSearch" => {
            if let Some(query) = first_string_field(obj, &["query", "Query"]) {
                return Some(json!({ "query": query }));
            }
        }
        _ => {}
    }

    // Generic command / file_path normalization.
    let command = first_string_field(
        obj,
        &["CommandLine", "command_line", "commandLine", "command"],
    );
    let cwd = first_string_field(
        obj,
        &[
            "Cwd",
            "WorkingDirectory",
            "working_dir",
            "workingDir",
            "cwd",
        ],
    );
    if let Some(command) = command {
        let mut normalized = serde_json::Map::new();
        normalized.insert("command".to_string(), Value::String(command));
        if let Some(cwd) = cwd {
            normalized.insert("cwd".to_string(), Value::String(cwd));
        }
        if let Some(summary) = first_string_field(obj, &["toolSummary", "description"]) {
            normalized.insert("description".to_string(), Value::String(summary));
        }
        return Some(Value::Object(normalized));
    }
    let file_path = first_string_field(
        obj,
        &[
            "file_path",
            "filePath",
            "TargetFile",
            "target_file",
            "path",
            "Path",
        ],
    );
    if let Some(path) = file_path {
        let mut normalized = obj.clone();
        normalized
            .entry("file_path".to_string())
            .or_insert_with(|| Value::String(path));
        return Some(Value::Object(normalized));
    }

    Some(raw_input.clone())
}

/// Whether `input` is complete enough to emit immediately on `tool_call` (as
/// opposed to waiting for a follow-up `tool_call_update` carrying a `diff`
/// content block or populated `rawInput`).
pub(crate) fn has_complete_tool_input(resolved_tool_name: &str, input: Option<&Value>) -> bool {
    let Some(val) = input else {
        return false;
    };
    let Some(obj) = val.as_object() else {
        return !val.is_null();
    };
    if obj.is_empty() {
        return false;
    }
    match resolved_tool_name {
        "Edit" => obj.contains_key("old_string") || obj.contains_key("new_string"),
        "Write" => obj.contains_key("content"),
        "MultiEdit" => obj
            .get("edits")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty()),
        _ => true,
    }
}

fn resolve_lazy_mcp_tool_name(update: &Value) -> Option<String> {
    let obj = update.get("rawInput")?.as_object()?;
    let server = first_string_field(obj, &["ServerName", "server_name", "serverName"])?;
    let tool = first_string_field(obj, &["ToolName", "tool_name", "toolName"])?;
    Some(format!("mcp__{server}__{tool}"))
}

fn is_lazy_mcp_envelope(obj: &serde_json::Map<String, Value>) -> bool {
    first_string_field(obj, &["ServerName", "server_name", "serverName"]).is_some()
        && first_string_field(obj, &["ToolName", "tool_name", "toolName"]).is_some()
}

fn first_string_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str)
            && !val.trim().is_empty()
        {
            return Some(val.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_antigravity_mcp_tool_names() {
        let known = vec!["claudette".to_string(), "my_db".to_string()];
        assert_eq!(
            normalize_acp_mcp_tool_name("mcp_claudette_send_to_user", &known).as_deref(),
            Some("mcp__claudette__send_to_user")
        );
        assert_eq!(
            normalize_acp_mcp_tool_name("mcp_my_db_run_query", &known).as_deref(),
            Some("mcp__my_db__run_query")
        );
        assert_eq!(
            normalize_acp_mcp_tool_name("mcp_context7_query-docs", &known).as_deref(),
            Some("mcp__context7__query-docs")
        );
        assert_eq!(
            normalize_acp_mcp_tool_name("mcp__already__canonical", &known).as_deref(),
            Some("mcp__already__canonical")
        );
        assert_eq!(normalize_acp_mcp_tool_name("read_file", &known), None);
    }

    #[test]
    fn normalizes_lazy_call_mcp_tool_name_and_unwraps_arguments() {
        let call = json!({
            "name": "call_mcp_tool",
            "kind": "other",
            "rawInput": {
                "ServerName": "claudette",
                "ToolName": "propose_factory",
                "Arguments": {
                    "goal": "Ship v2",
                    "tasks": [{ "title": "Task 1" }],
                    "reason": "Independent pieces"
                }
            }
        });
        let name = resolve_acp_tool_name_with_mcp(&call, None, &["claudette".to_string()]);
        assert_eq!(name, "mcp__claudette__propose_factory");
        let input = normalize_acp_tool_input_for_tool(&call, &name).unwrap();
        assert_eq!(input["goal"], "Ship v2");
        assert!(input.get("ServerName").is_none());

        // Follow-up update that arrives after an initial empty `call_mcp_tool`.
        let update = json!({
            "kind": "other",
            "rawInput": {
                "ServerName": "claudette",
                "ToolName": "doc_guide"
            }
        });
        let resolved = resolve_acp_tool_name_with_mcp(&update, Some("call_mcp_tool"), &[]);
        assert_eq!(resolved, "mcp__claudette__doc_guide");
        assert_eq!(
            normalize_acp_tool_input_for_tool(&update, &resolved),
            Some(json!({}))
        );
    }

    #[test]
    fn normalizes_update_steps_into_todowrite() {
        let update = json!({
            "name": "update_steps",
            "kind": "other",
            "rawInput": {
                "steps": [
                    { "title": "Inspect codebase", "status": "done" },
                    { "title": "Implement fix", "status": "in_progress" },
                    { "title": "Run tests", "status": "pending" }
                ]
            }
        });
        let name = resolve_acp_tool_name_with_mcp(&update, None, &[]);
        assert_eq!(name, "TodoWrite");
        let input = normalize_acp_tool_input_for_tool(&update, &name).unwrap();
        assert_eq!(
            input,
            json!({
                "todos": [
                    { "content": "Inspect codebase", "status": "completed" },
                    { "content": "Implement fix", "status": "in_progress" },
                    { "content": "Run tests", "status": "pending" }
                ]
            })
        );
    }

    #[test]
    fn normalizes_invoke_subagent_and_run_workflow() {
        let sub = json!({
            "name": "invoke_subagent",
            "kind": "other",
            "rawInput": {
                "Role": "Codebase Researcher",
                "TypeName": "research",
                "Prompt": "Find ACP handlers",
                "Model": "flash"
            }
        });
        let name = resolve_acp_tool_name_with_mcp(&sub, None, &[]);
        assert_eq!(name, "Agent");
        let input = normalize_acp_tool_input_for_tool(&sub, &name).unwrap();
        assert_eq!(input["description"], "Codebase Researcher");
        assert_eq!(input["prompt"], "Find ACP handlers");
        assert_eq!(input["subagent_type"], "research");
        assert_eq!(input["model"], "flash");

        let wf = json!({
            "name": "run_workflow",
            "kind": "other",
            "rawInput": { "Description": "Fan-out audit", "ScriptPath": "/tmp/audit.py" }
        });
        let wf_name = resolve_acp_tool_name_with_mcp(&wf, None, &[]);
        assert_eq!(wf_name, "Workflow");
        let wf_input = normalize_acp_tool_input_for_tool(&wf, &wf_name).unwrap();
        assert_eq!(wf_input["name"], "Fan-out audit");
    }

    #[test]
    fn normalizes_edit_file_write_file_and_search_web() {
        let edit = json!({
            "name": "edit_file",
            "kind": "edit",
            "rawInput": {
                "Path": "/repo/src/lib.rs",
                "Target": "old()",
                "Replacement": "new()"
            }
        });
        let edit_name = resolve_acp_tool_name_with_mcp(&edit, None, &[]);
        assert_eq!(edit_name, "Edit");
        assert_eq!(
            normalize_acp_tool_input_for_tool(&edit, &edit_name),
            Some(json!({
                "file_path": "/repo/src/lib.rs",
                "old_string": "old()",
                "new_string": "new()"
            }))
        );

        let multi = json!({
            "name": "edit_file",
            "kind": "edit",
            "rawInput": {
                "Path": "/repo/src/lib.rs",
                "Edits": [
                    { "Target": "a", "Replacement": "b" },
                    { "Target": "c", "Replacement": "d" }
                ]
            }
        });
        let multi_name = resolve_acp_tool_name_with_mcp(&multi, None, &[]);
        assert_eq!(multi_name, "MultiEdit");
        let multi_input = normalize_acp_tool_input_for_tool(&multi, &multi_name).unwrap();
        assert_eq!(multi_input["edits"].as_array().unwrap().len(), 2);

        let write = json!({
            "name": "write_file",
            "kind": "edit",
            "rawInput": { "Path": "/repo/new.txt", "Content": "hello\n" }
        });
        let write_name = resolve_acp_tool_name_with_mcp(&write, None, &[]);
        assert_eq!(write_name, "Write");
        assert_eq!(
            normalize_acp_tool_input_for_tool(&write, &write_name),
            Some(json!({ "file_path": "/repo/new.txt", "content": "hello\n" }))
        );

        let web = json!({
            "name": "search_web",
            "kind": "search",
            "rawInput": { "query": "rust acp protocol" }
        });
        let web_name = resolve_acp_tool_name_with_mcp(&web, None, &[]);
        assert_eq!(web_name, "WebSearch");
        assert_eq!(
            normalize_acp_tool_input_for_tool(&web, &web_name),
            Some(json!({ "query": "rust acp protocol" }))
        );
    }

    #[test]
    fn waits_for_diff_when_edit_tool_call_has_path_only() {
        assert!(!has_complete_tool_input(
            "Edit",
            Some(&json!({ "file_path": "/repo/a.rs" }))
        ));
        assert!(has_complete_tool_input(
            "Edit",
            Some(&json!({ "file_path": "/repo/a.rs", "old_string": "a", "new_string": "b" }))
        ));
        assert!(!has_complete_tool_input("Bash", Some(&json!({}))));
        assert!(has_complete_tool_input(
            "Bash",
            Some(&json!({ "command": "ls" }))
        ));
    }
}
