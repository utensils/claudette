//! What a turn's edit tools changed: files, line
//! counts and a short diff, from the tool input alone.
use std::collections::BTreeMap;

use serde_json::Value;

const MAX_LINES: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Added,
    Removed,
    Context,
    Hunk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
}

impl File {
    fn push(&mut self, kind: Kind, old: Option<usize>, new: Option<usize>, text: &str) {
        if self.lines.len() < MAX_LINES {
            self.lines.push(Line {
                kind,
                old,
                new,
                text: text.to_owned(),
            });
        }
    }
}

/// Files by path, each once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edits {
    pub files: Vec<File>,
}

impl Edits {
    pub fn added(&self) -> usize {
        self.files.iter().map(|f| f.added).sum()
    }

    pub fn removed(&self) -> usize {
        self.files.iter().map(|f| f.removed).sum()
    }

    /// Several edits of one file become one entry, parted by a hunk row.
    pub fn merge(files: impl IntoIterator<Item = File>) -> Option<Self> {
        let mut by_path = BTreeMap::<String, File>::new();
        for file in files {
            let Some(seen) = by_path.get_mut(&file.path) else {
                by_path.insert(file.path.clone(), file);
                continue;
            };
            seen.added += file.added;
            seen.removed += file.removed;
            if !seen.lines.is_empty() && !file.lines.is_empty() {
                seen.push(Kind::Hunk, None, None, "");
            }
            seen.lines.extend(file.lines);
            seen.lines.truncate(MAX_LINES);
        }
        let files: Vec<File> = by_path.into_values().collect();
        (!files.is_empty()).then_some(Self { files })
    }
}

/// The first of `fields` that holds a string.
pub fn text<'a>(input: &'a Value, fields: &[&str]) -> Option<&'a str> {
    fields.iter().find_map(|f| input.get(f)?.as_str())
}

const PATH: [&str; 2] = ["file_path", "path"];
const OLD: [&str; 2] = ["old_string", "old_str"];
const NEW: [&str; 2] = ["new_string", "new_str"];

/// The files one tool call edits.
pub fn of(tool: &str, input: &Value) -> Vec<File> {
    let tool = tool.to_ascii_lowercase();
    let path = text(input, &PATH);
    let direct = match tool.as_str() {
        "multiedit" => {
            let edits = input.get("edits").and_then(Value::as_array);
            let each = edits.into_iter().flatten();
            each.filter_map(|e| replaced(path, text(e, &OLD), text(e, &NEW)))
                .collect()
        }
        "write" => {
            let content = text(input, &["content"]);
            Vec::from_iter(content.and_then(|c| replaced(path, None, Some(c))))
        }
        "notebookedit" => Vec::from_iter(replaced(
            text(input, &["notebook_path"]),
            text(input, &["old_source", "source"]),
            text(input, &["new_source"]),
        )),
        t if t == "edit" || t.contains("str_replace") => {
            Vec::from_iter(replaced(path, text(input, &OLD), text(input, &NEW)))
        }
        _ => Vec::new(),
    };
    if !direct.is_empty() {
        return direct;
    }
    patch(input).map(|p| parse(&p)).unwrap_or_default()
}

fn replaced(path: Option<&str>, old: Option<&str>, new: Option<&str>) -> Option<File> {
    let path = path.filter(|p| !p.is_empty())?;
    old.or(new)?;
    let mut file = File {
        path: path.to_owned(),
        ..File::default()
    };
    for line in old.unwrap_or_default().lines() {
        file.removed += 1;
        file.push(Kind::Removed, Some(file.removed), None, line);
    }
    for line in new.unwrap_or_default().lines() {
        file.added += 1;
        file.push(Kind::Added, None, Some(file.added), line);
    }
    Some(file)
}

/// The patch a tool call carries: Codex's or Git's format, or Codex's
/// per-file `changes`.
pub fn patch(input: &Value) -> Option<String> {
    let is_patch = |s: &&str| s.contains("*** Begin Patch") || s.contains("diff --git ");
    let fields = ["patch", "input", "cmd", "command"];
    let mut values = fields.iter().filter_map(|f| input.get(f)?.as_str());
    if let Some(patch) = values.find(is_patch) {
        return Some(patch.to_owned());
    }
    let change = |c: &Value| {
        let path = text(c, &["path"]).filter(|p| !p.is_empty())?;
        let diff = text(c, &["diff"]).filter(|d| !d.is_empty())?;
        if is_patch(&diff) {
            return Some(diff.to_owned());
        }
        let (old, new) = match text(c, &["kind"]) {
            Some("add") => ("/dev/null".into(), format!("b/{path}")),
            Some("delete") => (format!("a/{path}"), "/dev/null".into()),
            _ => (format!("a/{path}"), format!("b/{path}")),
        };
        Some(format!(
            "diff --git a/{path} b/{path}\n--- {old}\n+++ {new}\n{diff}"
        ))
    };
    let changes = input.get("changes")?.as_array()?;
    let patches: Vec<String> = changes.iter().filter_map(change).collect();
    (!patches.is_empty()).then(|| patches.join("\n"))
}

fn parse(patch: &str) -> Vec<File> {
    let mut files: Vec<File> = Vec::new();
    let (mut old, mut new) = (None, None);
    let next = |n: &mut Option<usize>| {
        let at = *n;
        *n = at.map(|n| n + 1);
        at
    };
    for line in patch.lines() {
        if let Some(path) = file_header(line, files.is_empty()) {
            (old, new) = (None, None);
            let path = path
                .strip_prefix(['a', 'b'])
                .and_then(|p| p.strip_prefix('/'));
            let named = file_header(line, true).unwrap_or_default();
            files.push(File {
                path: path.unwrap_or(named).to_owned(),
                ..File::default()
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if let Some((o, n)) = hunk(line) {
            (old, new) = (Some(o), Some(n));
            if !file.lines.is_empty() {
                file.push(Kind::Hunk, None, None, line);
            }
        } else if ["+++", "---", "***"].iter().any(|p| line.starts_with(p)) {
        } else if let Some(text) = line.strip_prefix('+') {
            file.added += 1;
            file.push(Kind::Added, None, next(&mut new), text);
        } else if let Some(text) = line.strip_prefix('-') {
            file.removed += 1;
            file.push(Kind::Removed, next(&mut old), None, text);
        } else if let Some(text) = line.strip_prefix(' ') {
            let (o, n) = (next(&mut old), next(&mut new));
            file.push(Kind::Context, o, n, text);
        }
    }
    files.retain(|f| f.added + f.removed > 0);
    files
}

/// The path a patch line opens. `+++` counts only before any other header.
fn file_header(line: &str, first: bool) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("*** ") {
        let named = ["Add File: ", "Update File: ", "Delete File: "];
        return named.iter().find_map(|n| rest.strip_prefix(n));
    }
    if let Some(rest) = line.strip_prefix("diff --git a/") {
        return rest.rsplit_once(" b/").map(|(_, path)| path);
    }
    let path = line.strip_prefix("+++ ").filter(|_| first)?;
    (path != "/dev/null").then_some(path)
}

fn hunk(line: &str) -> Option<(usize, usize)> {
    let (old, rest) = line.strip_prefix("@@ -")?.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let start = |s: &str| s.split(',').next()?.parse().ok();
    Some((start(old)?, start(new)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn counts(files: &[File]) -> Vec<(&str, usize, usize)> {
        let count = |f: &'_ File| (f.added, f.removed);
        files
            .iter()
            .map(|f| (f.path.as_str(), count(f).0, count(f).1))
            .collect()
    }

    #[test]
    fn replacement_tools_count_whole_lines() {
        let edit = json!({"file_path": "/w/a.rs", "old_string": "x\ny\n", "new_string": "z"});
        assert_eq!(counts(&of("Edit", &edit)), [("/w/a.rs", 1, 2)]);
        let write = json!({"file_path": "b", "content": "1\r\n2\r\n"});
        let files = of("Write", &write);
        assert_eq!(counts(&files), [("b", 2, 0)]);
        assert_eq!(files[0].lines[1].text, "2");
        let edits = json!([{"old_string": "a", "new_string": "b"}, {"new_string": "c"}]);
        let multi = of("MultiEdit", &json!({"file_path": "c", "edits": edits}));
        let merged = Edits::merge(multi).unwrap();
        assert_eq!(counts(&merged.files), [("c", 2, 1)]);
        let kinds: Vec<Kind> = merged.files[0].lines.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, [Kind::Removed, Kind::Added, Kind::Hunk, Kind::Added]);
        assert!(of("Read", &json!({"file_path": "a"})).is_empty());
    }

    #[test]
    fn patches_number_their_lines_and_split_by_file() {
        let git = "diff --git a/src/x.rs b/src/x.rs\n--- a/src/x.rs\n+++ b/src/x.rs\n\
                   @@ -4,2 +4,2 @@ fn\n keep\n-old\n+new\n@@ -20 +20 @@\n+more";
        let files = of("shell", &json!({"command": git}));
        assert_eq!(counts(&files), [("src/x.rs", 2, 1)]);
        let at: Vec<_> = files[0].lines.iter().map(|l| (l.old, l.new)).collect();
        let hunk = (None, None);
        assert_eq!(
            at,
            [
                (Some(4), Some(4)),
                (Some(5), None),
                (None, Some(5)),
                hunk,
                (None, Some(20))
            ]
        );
        let codex = "*** Begin Patch\n*** Add File: n.txt\n+hi\n*** Update File: b/m.txt\n-x\n*** End Patch";
        let files = of("apply_patch", &json!({"input": codex}));
        assert_eq!(counts(&files), [("n.txt", 1, 0), ("m.txt", 0, 1)]);
        let changes =
            json!({"changes": [{"path": "q", "kind": "add", "diff": "@@ -0,0 +1 @@\n+q"}]});
        assert_eq!(counts(&of("fileChange", &changes)), [("q", 1, 0)]);
    }
}
