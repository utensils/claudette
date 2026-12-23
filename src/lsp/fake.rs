//! A language server for the tests: this test binary, started again with
//! only [`serve`] to run. The environment tells it how to behave.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use super::text::{Encoding, Text, TextEdit};
use super::{Config, Override};

pub const LOG: &str = "CLAUDETTE_FAKE_LSP_LOG";
/// `utf-8` and so on, `fail`, `child`, `slow` to leave, `dies`, a workspace
/// edit with `$ROOT` in its uris (the answer to a rename, and what a command
/// asks for), or one of these:
///
/// - `index`: every `old` in the project gets the new name, in the texts that
///   are open and in what was on disk when it started. It never looks again.
/// - `slowindex`: the same, and a rename takes it 0.3 s.
/// - `chase`: every answer to a rename names one more file.
/// - `burst`: a command asks for ten edits at once.
pub const MODE: &str = "CLAUDETTE_FAKE_LSP_MODE";

/// Settings that use the fake for Rust.
pub fn config() -> Config {
    let exe = std::env::current_exe().unwrap();
    let user = Override {
        command: exe.to_string_lossy().into_owned(),
        args: "--exact lsp::fake::serve --ignored --nocapture".into(),
        ..Override::default()
    };
    Config {
        enabled: true,
        servers: [("rust".to_owned(), user)].into(),
    }
}

fn log(line: &str) {
    let path = std::env::var_os(LOG).unwrap();
    let mut options = std::fs::OpenOptions::new();
    let mut file = options.create(true).append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
}

fn read(input: &mut impl BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if let Some(n) = line.strip_prefix("Content-Length: ") {
            length = n.trim().parse().unwrap();
        } else if line.trim().is_empty() {
            break;
        }
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn send(v: Value) {
    let body = v.to_string();
    let mut out = std::io::stdout().lock();
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    out.flush().unwrap();
}

fn capabilities(mode: &str) -> Value {
    json!({
        "positionEncoding": if mode.starts_with("utf") { mode } else { "utf-16" },
        "textDocumentSync": { "openClose": true, "change": 2, "save": true },
        "completionProvider": { "triggerCharacters": ["."], "resolveProvider": true },
        "hoverProvider": true,
        "definitionProvider": true,
        "renameProvider": true,
        "codeActionProvider": { "resolveProvider": true },
        "executeCommandProvider": { "commands": ["fake.fix"] },
        "documentFormattingProvider": true,
    })
}

/// What `index` knows: the texts by uri.
type Texts = std::collections::BTreeMap<String, String>;

fn index(root: &str) -> Texts {
    let folder = url::Url::parse(root).unwrap().to_file_path().unwrap();
    let files = std::fs::read_dir(folder).unwrap().flatten();
    let files = files.filter(|f| f.path().extension().is_some_and(|e| e == "rs"));
    let one = |f: std::fs::DirEntry| {
        let uri = url::Url::from_file_path(f.path()).unwrap().to_string();
        Some((uri, std::fs::read_to_string(f.path()).ok()?))
    };
    files.filter_map(one).collect()
}

/// Rename every `old`.
fn everywhere(disk: &Texts, open: &Texts, new: &str) -> Value {
    let mut all = disk.clone();
    all.extend(open.clone());
    let mut changes = serde_json::Map::new();
    for (uri, text) in all {
        let mut edits = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let word = |at: usize| {
                let next = line[at + 3..].chars().next();
                next.is_none_or(|c| !c.is_alphanumeric() && c != '_')
            };
            for (at, _) in line.match_indices("old").filter(|m| word(m.0)) {
                edits.push(json!({ "newText": new, "range": {
                    "start": { "line": i, "character": at },
                    "end": { "line": i, "character": at + 3 },
                } }));
            }
        }
        if !edits.is_empty() {
            changes.insert(uri, edits.into());
        }
    }
    json!({ "changes": changes })
}

fn name(uri: &Value) -> &str {
    let uri = uri.as_str().unwrap_or_default();
    uri.rsplit_once('/').map_or("", |(_, name)| name)
}

#[test]
#[ignore = "a server that other tests start"]
#[allow(clippy::zombie_processes)] // The tests check that it is ended.
fn serve() {
    if std::env::var_os(LOG).is_none() {
        return;
    }
    let mode = std::env::var(MODE).unwrap_or_default();
    log(&format!("start {}", std::process::id()));
    if mode == "fail" {
        eprintln!("error: no toolchain");
        std::process::exit(1);
    }
    #[cfg(unix)]
    if mode == "child" {
        use std::os::unix::process::CommandExt;
        let mut cmd = crate::process::std_command("sleep");
        let child = cmd.arg("600").process_group(0).spawn().unwrap();
        log(&format!("child {}", child.id()));
    }
    if mode == "dies" {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::process::exit(3);
        });
    }
    let mut input = std::io::stdin().lock();
    let mut text = Text::default();
    let mut root = Value::Null;
    // Replies that wait: for the next change, and for the client's own reply.
    let (mut late, mut command) = (None, None);
    let (mut disk, mut open) = (Texts::new(), Texts::new());
    let mut renames = 0;
    while let Some(m) = read(&mut input) {
        let method = m["method"].as_str().unwrap_or_default().to_owned();
        let p = &m["params"];
        if method.is_empty() {
            log(&format!("reply {}", m["result"]));
            if let Some(id) = command.take() {
                send(json!({ "id": id, "result": null }));
            }
            continue;
        }
        log(&method);
        let uri = p["textDocument"]["uri"].clone();
        let whole = json!({
            "start": { "line": 0, "character": 0 },
            "end": { "line": 0, "character": 1 },
        });
        let edit = json!({ "changes": { uri.as_str().unwrap_or("x"): [
            { "range": whole, "newText": "X" },
        ] } });
        let scripted = || {
            let root = root.as_str().unwrap_or_default();
            serde_json::from_str::<Value>(&mode.replace("$ROOT", root)).ok()
        };
        let result = match method.as_str() {
            "initialize" => {
                root = p["rootUri"].clone();
                if mode == "index" || mode == "slowindex" {
                    disk = index(root.as_str().unwrap());
                }
                json!({ "capabilities": capabilities(&mode) })
            }
            "textDocument/didOpen" => {
                log(&format!("opened {}", name(&uri)));
                let whole_text = p["textDocument"]["text"].as_str().unwrap();
                open.insert(uri.as_str().unwrap().into(), whole_text.into());
                if name(&uri) != "a.rs" {
                    continue;
                }
                let encoding = Encoding::from_name(Some(&mode));
                text = Text::new(p["textDocument"]["text"].as_str().unwrap(), encoding);
                let problem = json!({ "range": whole, "severity": 2, "message": "odd" });
                send(
                    json!({ "method": "textDocument/publishDiagnostics", "params": {
                    "uri": uri, "version": p["textDocument"]["version"], "diagnostics": [problem],
                } }),
                );
                continue;
            }
            "textDocument/didChange" => {
                for c in p["contentChanges"].as_array().unwrap() {
                    let edit = TextEdit {
                        span: text.span(&c["range"]).unwrap(),
                        text: c["text"].as_str().unwrap().to_owned(),
                    };
                    text = Text::new(&text.edited(vec![edit], "\n"), text.encoding);
                }
                open.insert(uri.as_str().unwrap().into(), text.joined());
                if let Some(reply) = late.take() {
                    send(reply);
                }
                continue;
            }
            "textDocument/didClose" => {
                log(&format!("closed {}", name(&uri)));
                open.remove(uri.as_str().unwrap());
                continue;
            }
            "workspace/didChangeWatchedFiles" => {
                for c in p["changes"].as_array().unwrap() {
                    let (_, name) = c["uri"].as_str().unwrap().rsplit_once('/').unwrap();
                    log(&format!("file {name} {}", c["type"]));
                }
                if let Some(reply) = late.take() {
                    send(reply);
                }
                continue;
            }
            "textDocument/completion" => json!([{ "label": "alpha" }, { "label": "beta" }]),
            "completionItem/resolve" => json!({
                "label": p["label"], "documentation": "about",
                "additionalTextEdits": [{ "range": whole, "newText": "use" }],
            }),
            // What it knows of the text.
            "textDocument/hover" => {
                let all = text.joined();
                if all.contains("CRASH") {
                    eprintln!("thread main panicked");
                    std::process::exit(3);
                }
                if all.contains("HANG") {
                    continue;
                }
                if all.contains("PUSH") {
                    send(json!({
                        "id": 901, "method": "workspace/applyEdit", "params": { "edit": {} },
                    }));
                }
                json!({ "contents": all })
            }
            "textDocument/definition" => json!({ "uri": uri, "range": whole }),
            "textDocument/rename" => {
                renames += 1;
                let new = p["newName"].as_str().unwrap();
                let edit = match mode.as_str() {
                    "index" => everywhere(&disk, &open, new),
                    "slowindex" => {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        everywhere(&disk, &open, new)
                    }
                    "chase" => {
                        let root = root.as_str().unwrap();
                        let one = |i| {
                            let edit = json!({ "range": whole, "newText": "X" });
                            (format!("{root}/f{i}.rs"), json!([edit]))
                        };
                        json!({ "changes": (0..renames).map(one).collect::<serde_json::Map<_, _>>() })
                    }
                    _ => scripted().unwrap_or(edit),
                };
                // The first answer, or the second.
                if new == "late" && renames == 1 || new == "later" && renames == 2 {
                    late = Some(json!({ "id": m["id"], "result": edit }));
                    continue;
                }
                edit
            }
            "textDocument/codeAction" if mode == "index" => json!([
                { "title": "Fix", "kind": "quickfix", "edit": everywhere(&disk, &open, "new") },
                { "title": "Run", "command": "fake.fix" },
            ]),
            "textDocument/codeAction" => json!([
                { "title": format!("Fix {}", p["context"]["diagnostics"][0]["message"]), "kind": "quickfix" },
            ]),
            "codeAction/resolve" => json!({
                "title": "", "edit": {}, "command": { "title": "", "command": "fake.fix" },
            }),
            "workspace/executeCommand" => {
                let edit = match mode.as_str() {
                    "index" => everywhere(&disk, &open, "new"),
                    "burst" => json!({ "changes": { format!("{}/a.rs", root.as_str().unwrap()): [
                        { "range": whole, "newText": "X" },
                    ] } }),
                    _ => scripted().unwrap_or(json!({})),
                };
                for i in 0..if mode == "burst" { 10 } else { 1 } {
                    send(json!({
                        "id": 900 + i, "method": "workspace/applyEdit",
                        "params": { "edit": edit },
                    }));
                }
                command = Some(m["id"].clone());
                continue;
            }
            "shutdown" => {
                if mode == "slow" {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                }
                Value::Null
            }
            "exit" => return,
            _ => Value::Null,
        };
        if let Some(id) = m.get("id") {
            send(json!({ "id": id, "result": result }));
        }
    }
    log("eof");
}
