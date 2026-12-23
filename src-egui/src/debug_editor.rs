//! Debug-server verb of the code editor, for UAT:
//!
//! - `editor_state`: the open file, its cursor, suggestions and problems, and
//!   what the row with the path says of its language server.

use serde_json::{Value, json};

use crate::state::{AppState, Pane};

pub const VERBS: [&str; 1] = ["editor_state"];

pub fn state(s: &AppState) -> Result<Value, String> {
    let ws = s.selected_workspace.as_deref().ok_or("no workspace")?;
    let Pane::File { path } = s.pane(ws) else {
        return Err("no file tab is showing".into());
    };
    let doc = s.docs.get(&crate::editor::key(ws, path));
    let doc = doc.ok_or("the file is not open")?;
    let problem = |p: &crate::editor::Problem| {
        json!({
            "line": p.from.line,
            "col": p.from.col,
            "message": p.message,
            "source": p.source,
            "severity": format!("{:?}", p.severity),
        })
    };
    let chip = crate::editor::intel::status::of(s, ws, path);
    Ok(json!({
        "path": path,
        "text": doc.text(),
        "dirty": doc.is_dirty(),
        "read_only": doc.buf.read_only(),
        "line": doc.sel.head.line,
        "col": doc.sel.head.col,
        "selected": doc.selected_text(),
        "suggestions": doc.suggestions().take(200).collect::<Vec<_>>(),
        "problems": doc.problems().iter().map(problem).collect::<Vec<_>>(),
        "server_on": doc.intel.on,
        "server": chip.map(|c| json!({ "text": c.server, "tip": c.tip, "trouble": c.trouble })),
    }))
}
