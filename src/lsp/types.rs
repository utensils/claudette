//! What the editor needs from a server's answers, read from JSON by hand:
//! the full set of protocol types would cost far more binary than this.
//! Anything unexpected is left out, never an error.

use serde_json::{Map, Value, json};

use super::text::{Pos, Span, Text, TextEdit};

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// Markdown from any of the shapes the protocol has for text.
pub fn markdown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let parts = parts.iter().map(markdown).filter(|p| !p.is_empty());
            parts.collect::<Vec<_>>().join("\n\n---\n\n")
        }
        Value::Object(_) => {
            let text = str_of(v, "value").unwrap_or_default();
            if let Some(lang) = str_of(v, "language") {
                format!("```{lang}\n{text}\n```")
            } else if str_of(v, "kind") == Some("plaintext") {
                plain(text)
            } else {
                text.to_owned()
            }
        }
        _ => String::new(),
    }
}

/// Plain text that a Markdown renderer shows as it is.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        } else if c == '\n' {
            out.push_str("  ");
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------- features

/// What a server said it can do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Features {
    pub completion: bool,
    pub completion_triggers: Vec<char>,
    pub completion_resolve: bool,
    pub signature: bool,
    pub signature_triggers: Vec<char>,
    pub hover: bool,
    pub definition: bool,
    pub references: bool,
    pub rename: bool,
    pub prepare_rename: bool,
    pub actions: bool,
    pub action_resolve: bool,
    pub format: bool,
    /// Diagnostics come only when asked for.
    pub pull_diagnostics: bool,
    pub commands: Vec<String>,
    /// Wants whole texts instead of changes.
    pub full_sync: bool,
    /// Wants no text at all.
    pub no_sync: bool,
    pub save: bool,
    pub save_text: bool,
}

impl Features {
    pub fn read(caps: &Value) -> Self {
        let get = |key: &str| caps.get(key).unwrap_or(&Value::Null);
        // A provider is `true` or an object of options.
        let has = |key: &str| get(key).is_object() || get(key) == &Value::Bool(true);
        let chars = |v: &Value, key: &str| -> Vec<char> {
            let all = list(v.get(key).unwrap_or(&Value::Null)).iter();
            all.filter_map(|c| c.as_str()?.chars().next()).collect()
        };
        let (completion, signature) = (get("completionProvider"), get("signatureHelpProvider"));
        let mut signature_triggers = chars(signature, "triggerCharacters");
        signature_triggers.extend(chars(signature, "retriggerCharacters"));
        let sync = get("textDocumentSync");
        let kind = sync.as_u64().or_else(|| sync.get("change")?.as_u64());
        let save = sync.get("save").unwrap_or(&Value::Null);
        let commands = get("executeCommandProvider").get("commands");
        let commands = list(commands.unwrap_or(&Value::Null)).iter();
        Self {
            completion: has("completionProvider"),
            completion_triggers: chars(completion, "triggerCharacters"),
            completion_resolve: flag(completion, "resolveProvider"),
            signature: has("signatureHelpProvider"),
            signature_triggers,
            hover: has("hoverProvider"),
            definition: has("definitionProvider"),
            references: has("referencesProvider"),
            rename: has("renameProvider"),
            prepare_rename: flag(get("renameProvider"), "prepareProvider"),
            actions: has("codeActionProvider"),
            action_resolve: flag(get("codeActionProvider"), "resolveProvider"),
            format: has("documentFormattingProvider"),
            pull_diagnostics: has("diagnosticProvider"),
            commands: commands
                .filter_map(|c| c.as_str().map(str::to_owned))
                .collect(),
            full_sync: kind == Some(1),
            no_sync: kind.unwrap_or(0) == 0,
            save: save.is_object() || save == &Value::Bool(true) || sync.is_u64(),
            save_text: flag(save, "includeText"),
        }
    }
}

/// The client's side of the same.
pub fn client_capabilities() -> Value {
    // Text is a tenth of the code that would build the same value.
    serde_json::from_str(include_str!("capabilities.json")).unwrap_or_default()
}

// -------------------------------------------------------------- completion

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Item {
    pub label: String,
    /// Follows the label directly, such as a signature.
    pub suffix: String,
    /// At the end of the row, such as a type or a module.
    pub detail: String,
    /// `CompletionItemKind`, 0 when unknown.
    pub kind: u8,
    pub filter: String,
    pub sort: String,
    pub insert: String,
    pub snippet: bool,
    /// Its further lines are indented already.
    pub as_is: bool,
    /// What it replaces. `None`: the word before the cursor.
    pub span: Option<Span>,
    pub preselect: bool,
    pub deprecated: bool,
    pub doc: String,
    /// Edits elsewhere, such as an import.
    pub extra: Vec<TextEdit>,
}

/// What the items of a list have in common unless they say otherwise. Kept
/// once: a copy in each of them can be thousands of times as large.
#[derive(Debug, Default, PartialEq)]
pub struct Defaults(Map<String, Value>);

impl Defaults {
    fn or<'a>(&'a self, v: &'a Value, key: &str) -> Option<&'a Value> {
        v.get(key).or_else(|| self.0.get(key))
    }

    /// The item as the server knows it, to ask about it.
    pub fn whole(&self, item: &Value) -> Value {
        let mut whole = item.clone();
        if let Some(own) = whole.as_object_mut() {
            for (key, value) in self.0.iter().filter(|d| d.0 != "editRange") {
                if !own.contains_key(key) {
                    own.insert(key.clone(), value.clone());
                }
            }
        }
        whole
    }
}

/// More than anybody looks through; it bounds what one answer can cost.
const MOST_ITEMS: usize = 10_000;

/// The items as they came, for `completionItem/resolve`, and whether typing
/// on needs a new answer.
pub fn raw_items(mut v: Value) -> (Vec<Value>, Defaults, bool) {
    let incomplete = flag(&v, "isIncomplete");
    let defaults = match v.get_mut("itemDefaults").map(Value::take) {
        Some(Value::Object(defaults)) => Defaults(defaults),
        _ => Defaults::default(),
    };
    let mut items = match v.get_mut("items").map(Value::take).unwrap_or(v) {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    let cut = items.len() > MOST_ITEMS;
    items.truncate(MOST_ITEMS);
    (items, defaults, incomplete || cut)
}

pub fn item(v: &Value, defaults: &Defaults, text: &Text) -> Option<Item> {
    let label = str_of(v, "label")?;
    let edit = v.get("textEdit").filter(|e| !e.is_null());
    let common = defaults.0.get("editRange").filter(|_| edit.is_none());
    let range = edit.and_then(|e| e.get("insert").or(e.get("range")));
    let range = range.or(common.map(|r| r.get("insert").unwrap_or(r)));
    let insert = match (edit, common) {
        (None, Some(_)) => str_of(v, "textEditText"),
        (edit, _) => edit
            .and_then(|e| str_of(e, "newText"))
            .or(str_of(v, "insertText")),
    };
    let more = v.get("labelDetails").unwrap_or(&Value::Null);
    let suffix = str_of(more, "detail").unwrap_or_default();
    let detail = str_of(more, "description")
        .or(str_of(v, "detail"))
        .unwrap_or_default();
    let tags = list(v.get("tags").unwrap_or(&Value::Null));
    let format = defaults.or(v, "insertTextFormat").and_then(Value::as_u64);
    Some(Item {
        label: label.trim_start().to_owned(),
        suffix: suffix.to_owned(),
        detail: detail.lines().next().unwrap_or_default().to_owned(),
        kind: v.get("kind").and_then(Value::as_u64).unwrap_or(0) as u8,
        filter: str_of(v, "filterText").unwrap_or(label).trim().to_owned(),
        sort: str_of(v, "sortText").unwrap_or(label).to_owned(),
        insert: insert.unwrap_or(label).to_owned(),
        snippet: format == Some(2),
        as_is: v.get("insertTextMode").and_then(Value::as_u64) == Some(1),
        span: range.and_then(|r| text.span(r)),
        preselect: flag(v, "preselect"),
        deprecated: flag(v, "deprecated") || tags.iter().any(|t| t == 1),
        doc: item_doc(v),
        extra: extra(v, text),
    })
}

/// The full signature and the documentation, for the panel beside the list.
pub fn item_doc(v: &Value) -> String {
    let detail = str_of(v, "detail").unwrap_or_default();
    let doc = v.get("documentation").map(markdown).unwrap_or_default();
    if detail.is_empty() {
        doc
    } else if doc.is_empty() {
        format!("```\n{detail}\n```")
    } else {
        format!("```\n{detail}\n```\n\n{doc}")
    }
}

pub fn extra(v: &Value, text: &Text) -> Vec<TextEdit> {
    let edits = list(v.get("additionalTextEdits").unwrap_or(&Value::Null));
    edits.iter().filter_map(|e| text.edit(e)).collect()
}

// --------------------------------------------------- hover and signatures

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hover {
    pub text: String,
    pub span: Option<Span>,
}

pub fn hover(v: &Value, text: &Text) -> Option<Hover> {
    let body = markdown(v.get("contents")?);
    (!body.trim().is_empty()).then(|| Hover {
        text: body,
        span: v.get("range").and_then(|r| text.span(r)),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    /// Characters of the label that are the current parameter.
    pub active: Option<(usize, usize)>,
    pub doc: String,
    /// The documentation of that parameter.
    pub param: String,
    /// This one and how many there are.
    pub index: usize,
    pub count: usize,
}

pub fn signature(v: &Value) -> Option<Signature> {
    let all = list(v.get("signatures")?);
    let n = |v: &Value, key: &str| v.get(key).and_then(Value::as_u64).map(|n| n as usize);
    let index = n(v, "activeSignature")
        .unwrap_or(0)
        .min(all.len().max(1) - 1);
    let s = all.get(index)?;
    let label = str_of(s, "label")?.to_owned();
    let at = n(s, "activeParameter")
        .or(n(v, "activeParameter"))
        .unwrap_or(0);
    let param = list(s.get("parameters").unwrap_or(&Value::Null)).get(at);
    let active = param.and_then(|p| match p.get("label")? {
        Value::String(name) => {
            let from = label.find(name.as_str())?;
            let from = label[..from].chars().count();
            Some((from, from + name.chars().count()))
        }
        // Offsets are UTF-16 whatever the positions are in.
        range => {
            let units = |i: usize| {
                let at = range.get(i)?.as_u64()? as usize;
                Some(super::text::Encoding::Utf16.chars(&label, at))
            };
            Some((units(0)?, units(1)?))
        }
    });
    let doc = |v: &Value| v.get("documentation").map(markdown).unwrap_or_default();
    Some(Signature {
        active,
        doc: doc(s),
        param: param.map(doc).unwrap_or_default(),
        index,
        count: all.len(),
        label,
    })
}

// ------------------------------------------------------------- diagnostics

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub severity: Severity,
    pub message: String,
    /// The tool and its code for this, such as `rustc E0308`.
    pub source: String,
    /// The code is not used: it is drawn faint, not underlined.
    pub unused: bool,
}

pub fn diagnostic(v: &Value, text: &Text) -> Option<Diagnostic> {
    let code = match v.get("code") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let source = str_of(v, "source").unwrap_or_default();
    let tags = list(v.get("tags").unwrap_or(&Value::Null));
    Some(Diagnostic {
        span: text.span(v.get("range")?)?,
        severity: match v.get("severity").and_then(Value::as_u64) {
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            _ => Severity::Error,
        },
        message: str_of(v, "message")?.to_owned(),
        source: format!("{source} {code}").trim().to_owned(),
        unused: tags.iter().any(|t| t == 1),
    })
}

// ----------------------------------------------------------- code actions

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub title: String,
    pub preferred: bool,
    pub fix: bool,
}

/// The actions that can be carried out, with the list they came in.
pub fn actions(v: Value, commands: &[String]) -> (Vec<Action>, Vec<Value>) {
    let raw = match v {
        Value::Array(all) => all,
        _ => Vec::new(),
    };
    let runs = |a: &Value| command(a).is_none_or(|(name, _)| commands.contains(&name));
    let usable = |a: &Value| a.get("disabled").is_none_or(Value::is_null) && runs(a);
    let mut out: Vec<(Action, Value)> = raw
        .into_iter()
        .filter(usable)
        .filter_map(|a| {
            let kind = str_of(&a, "kind").unwrap_or_default();
            let action = Action {
                title: str_of(&a, "title")?.to_owned(),
                preferred: flag(&a, "isPreferred"),
                fix: kind.starts_with("quickfix"),
            };
            Some((action, a))
        })
        .collect();
    super::text::sort(&mut out, |(a, _)| {
        [!a.fix as usize, !a.preferred as usize, 0, 0, 0]
    });
    out.into_iter().unzip()
}

/// The command of an action, or the action that is only a command.
pub fn command(action: &Value) -> Option<(String, Value)> {
    let c = match action.get("command")? {
        Value::String(_) => action,
        c => c,
    };
    let args = c.get("arguments").cloned().unwrap_or(json!([]));
    Some((str_of(c, "command")?.to_owned(), args))
}

// --------------------------------------------------------------- locations

/// `Location`, `Location[]` or `LocationLink[]`, as uri and range.
pub fn locations(v: &Value) -> Vec<(String, Value)> {
    let one = std::slice::from_ref(v);
    let all = v.as_array().map_or(one, Vec::as_slice).iter();
    let read = |l: &Value| {
        let uri = str_of(l, "uri").or(str_of(l, "targetUri"))?;
        let range = l.get("range").or(l.get("targetSelectionRange"))?;
        Some((uri.to_owned(), range.clone()))
    };
    all.filter_map(read).collect()
}

/// What a server wants to change in one file.
#[derive(Debug, Clone, PartialEq)]
pub struct FileEdits {
    pub uri: String,
    /// The version of the text that the edits are for, if the server says.
    pub version: Option<u64>,
    pub edits: Vec<Value>,
}

/// The files of a workspace edit. `None` when it also wants to create, rename
/// or delete files, which was never offered.
pub fn document_edits(v: &Value) -> Option<Vec<FileEdits>> {
    if let Some(all) = v.get("documentChanges").and_then(Value::as_array) {
        let read = |c: &Value| {
            let file = c.get("textDocument")?;
            Some(FileEdits {
                uri: str_of(file, "uri")?.to_owned(),
                // Some servers send 0 for every file.
                version: file
                    .get("version")
                    .and_then(Value::as_u64)
                    .filter(|v| *v > 0),
                edits: list(c.get("edits")?).to_vec(),
            })
        };
        return all.iter().map(read).collect();
    }
    let all = v.get("changes").and_then(Value::as_object);
    let read = |(uri, edits): (&String, &Value)| FileEdits {
        uri: uri.clone(),
        version: None,
        edits: list(edits).to_vec(),
    };
    Some(all.into_iter().flatten().map(read).collect())
}

/// `prepareRename`: the name to change and where it is.
pub fn rename_target(v: &Value, text: &Text) -> Option<(Option<Span>, Option<String>)> {
    if flag(v, "defaultBehavior") {
        return Some((None, None));
    }
    let range = v.get("range").unwrap_or(v);
    let name = str_of(v, "placeholder").map(str::to_owned);
    Some((Some(text.span(range)?), name))
}

pub fn caret(p: Pos) -> Span {
    (p, p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::text::Encoding;

    #[test]
    fn the_capabilities_are_valid() {
        let all = client_capabilities();
        assert_eq!(all["textDocument"]["rename"]["prepareSupport"], true);
        assert_eq!(all["general"]["positionEncodings"][0], "utf-16");
    }

    fn range(line: usize, a: usize, b: usize) -> Value {
        json!({ "start": { "line": line, "character": a }, "end": { "line": line, "character": b } })
    }

    #[test]
    fn completion_reads_defaults_details_and_both_kinds_of_edit() {
        let text = Text::new("🦀 let v = va", Encoding::Utf16);
        let answer = json!({
            "isIncomplete": true,
            "itemDefaults": { "editRange": range(0, 11, 13), "insertTextFormat": 2, "data": 7 },
            "items": [
                { "label": "value", "kind": 6, "detail": "i32\nmore", "tags": [1] },
                {
                    "label": "vars", "filterText": "va", "insertTextFormat": 1, "data": 8, "insertTextMode": 1,
                    "labelDetails": { "detail": "(x)", "description": "std" },
                    "textEdit": { "newText": "vars()", "insert": range(0, 11, 12), "replace": range(0, 11, 13) },
                    "additionalTextEdits": [{ "range": range(0, 0, 0), "newText": "use" }],
                },
                { "nonsense": true },
            ],
        });
        let (raw, defaults, incomplete) = raw_items(answer);
        assert!(incomplete);
        // What they share is there once, and in the one that is asked about.
        assert_eq!(raw[0].get("data"), None);
        let data = |i: usize| defaults.whole(&raw[i])["data"].clone();
        assert_eq!((data(0), data(1)), (json!(7), json!(8)));
        let items = raw.iter().filter_map(|v| item(v, &defaults, &text));
        let items: Vec<Item> = items.collect();
        assert_eq!(items.len(), 2);
        let at = |a, b| Some((Pos { line: 0, col: a }, Pos { line: 0, col: b }));
        assert_eq!(
            (items[0].span, items[0].insert.as_str()),
            (at(10, 12), "value")
        );
        assert!(items[0].snippet && items[0].deprecated && items[0].detail == "i32");
        assert_eq!(
            (items[1].span, items[1].insert.as_str()),
            (at(10, 11), "vars()")
        );
        assert_eq!(
            (items[1].suffix.as_str(), items[1].detail.as_str()),
            ("(x)", "std")
        );
        assert_eq!(items[1].extra.len(), 1);
        assert!(items[1].as_is && !items[0].as_is);
        assert_eq!(raw_items(Value::Null), (vec![], Defaults::default(), false));
        assert_eq!(raw_items(json!([{ "label": "a" }])).0.len(), 1);
    }

    #[test]
    fn features_come_from_booleans_objects_and_numbers() {
        let f = Features::read(&json!({
            "textDocumentSync": 1,
            "hoverProvider": true,
            "renameProvider": { "prepareProvider": true },
            "definitionProvider": false,
            "completionProvider": { "triggerCharacters": [".", "::"], "resolveProvider": true },
        }));
        assert!(f.full_sync && !f.no_sync && f.save && f.hover && f.rename && f.prepare_rename);
        assert!(!f.definition && !f.format && f.completion_resolve);
        assert_eq!(f.completion_triggers, ['.', ':']);
        let f = Features::read(&json!({
            "textDocumentSync": { "openClose": true, "change": 2, "save": { "includeText": true } },
        }));
        assert!(!f.full_sync && !f.no_sync && f.save_text && !f.completion);
        assert!(Features::read(&json!({})).no_sync);
    }

    #[test]
    fn a_signature_marks_its_parameter() {
        let s = signature(&json!({
            "signatures": [
                { "label": "f()" },
                {
                    "label": "f(🦀: i32, b: u8)",
                    "parameters": [{ "label": [2, 9] }, { "label": "b: u8", "documentation": "the b" }],
                },
            ],
            "activeSignature": 1, "activeParameter": 1,
        }))
        .unwrap();
        assert_eq!((s.active, s.param.as_str()), (Some((10, 15)), "the b"));
        assert_eq!((s.index, s.count), (1, 2));
        let first = json!({ "signatures": [{ "label": "f(🦀: i32)", "parameters": [{ "label": [2, 9] }] }] });
        assert_eq!(signature(&first).unwrap().active, Some((2, 8)));
        assert_eq!(signature(&Value::Null), None);
        assert_eq!(signature(&json!({ "signatures": [] })), None);
    }

    #[test]
    fn edits_that_move_files_are_refused_and_foreign_commands_hidden() {
        let ok = json!({ "documentChanges": [{ "textDocument": { "uri": "file:///a" }, "edits": [{}] }] });
        assert_eq!(document_edits(&ok).unwrap()[0].edits.len(), 1);
        let bad = json!({ "documentChanges": [{ "kind": "delete", "uri": "file:///a" }] });
        assert_eq!(document_edits(&bad), None);
        let list = json!([
            { "title": "Extract", "kind": "refactor.extract", "edit": {} },
            { "title": "Run", "command": "editor.run", "arguments": [] },
            { "title": "Import", "kind": "quickfix", "command": { "command": "ok", "title": "" } },
            { "title": "No", "disabled": { "reason": "x" } },
        ]);
        let (seen, raw) = actions(list, &["ok".into()]);
        let titles: Vec<_> = seen.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["Import", "Extract"]);
        assert_eq!(command(&raw[0]).unwrap().0, "ok");
    }

    #[test]
    fn plain_text_is_not_read_as_markdown() {
        let v = json!({ "kind": "plaintext", "value": "a * b\n<c>" });
        assert_eq!(markdown(&v), "a \\* b  \n\\<c\\>");
        let v = json!([{ "language": "rust", "value": "fn a()" }, "Text", ""]);
        assert_eq!(markdown(&v), "```rust\nfn a()\n```\n\n---\n\nText");
    }
}
