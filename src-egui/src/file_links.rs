//! Chat file references. Resolve links against the snapshot behind Files,
//! without probing disk. External chat artifacts use a separate confirmation.
mod external;
use crate::{
    backend::Layer,
    editor::Jump,
    state::{Action, AppState},
    ui::blocks::{BlockHost, BlockIntent, push_intent},
};
pub use external::ExternalFile;
use std::{collections::HashMap, path::Path};

#[derive(Debug, Default)]
pub struct Index {
    paths: Vec<String>,
    by_name: HashMap<String, Option<u32>>,
}

impl PartialEq for Index {
    fn eq(&self, other: &Self) -> bool {
        self.paths == other.paths
    }
}

impl std::ops::Deref for Index {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.paths
    }
}

impl Index {
    /// The backend listing is a sorted, deduplicated BTreeSet. Reuse it
    /// for exact matches. A basename is a link only when unambiguous.
    pub fn new(paths: Vec<String>) -> Self {
        let mut by_name = HashMap::with_capacity(paths.len());
        for (i, path) in paths.iter().enumerate() {
            let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
            by_name
                .entry(name)
                .and_modify(|v| *v = None)
                .or_insert(Some(i as u32));
        }
        Self { paths, by_name }
    }

    fn resolve(&self, path: &str) -> Option<&str> {
        if let Ok(i) = self.paths.binary_search_by(|s| s.as_str().cmp(path)) {
            return Some(&self.paths[i]);
        }
        if path.contains('/') {
            return None;
        }
        let i = (*self.by_name.get(&path.to_lowercase())?)?;
        Some(&self.paths[i as usize])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub jump: Option<Jump>,
}

fn number(s: &str) -> Option<usize> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse::<usize>().ok().map(|n| n.max(1))
}

fn point(s: &str) -> Option<(usize, Option<usize>)> {
    match s.split_once(':') {
        Some((r, c)) => Some((number(r)?, Some(number(c)?))),
        None => Some((number(s)?, None)),
    }
}

fn location(s: &str) -> Option<(&str, Jump)> {
    // Skip the colon in an absolute Windows path.
    let (start, tail) = if s.as_bytes().get(1) == Some(&b':') && s.as_bytes().get(2) == Some(&b'/')
    {
        (2, &s[2..])
    } else {
        (0, s)
    };
    let colon = start + tail.find(':')?;
    let path = &s[..colon];
    let suffix = &s[colon + 1..];
    let (first, column, last, end_column) = if let Some((a, b)) = suffix.split_once('-') {
        let (r, c) = point(a)?;
        let (rr, cc) = point(b)?;
        (r, c, rr, cc)
    } else {
        let (r, c) = point(suffix)?;
        (r, c, r, None)
    };
    Some((
        path,
        Jump::Select {
            first,
            column,
            last,
            end_column,
        },
    ))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Origin {
    Prose,
    Markdown,
    Tool,
}

// macOS reports /private/tmp and /private/var from realpath, while
// agents commonly use the shell spelling. Only derive a relative tab
// name here. The backend still resolves it under the selected worktree.
#[cfg(target_os = "macos")]
fn unalias(path: &Path) -> &Path {
    path.to_str()
        .and_then(|s| s.strip_prefix("/private"))
        .filter(|s| s.starts_with("/tmp/") || s.starts_with("/var/") || s.starts_with("/etc/"))
        .map(Path::new)
        .unwrap_or(path)
}

fn relative(path: &str, root: &Path) -> Option<String> {
    let path = path.strip_prefix("./").unwrap_or(path);
    if path.is_empty()
        || path.starts_with("//")
        || path.contains(['\0', '\n', '\r'])
        || path
            .split('/')
            .any(|part| part == ".." || part.eq_ignore_ascii_case(".git"))
    {
        return None;
    }
    let relative = Path::new(path).strip_prefix(root);
    #[cfg(target_os = "macos")]
    let relative = relative.or_else(|_| unalias(Path::new(path)).strip_prefix(unalias(root)));
    if let Ok(p) = relative {
        let rel = p.to_str()?.replace('\\', "/");
        return (!rel.is_empty() && !rel.contains(':')).then_some(rel);
    }
    if path.starts_with('/') || path.starts_with("~/") || path.as_bytes().get(1) == Some(&b':') {
        // Agents can mention the same file in a sibling worktree.
        let (_, rest) = path.split_once("/.claudette/workspaces/")?;
        let mut parts = rest.splitn(3, '/');
        if parts.next()?.is_empty() || parts.next()?.is_empty() {
            return None;
        }
        let name = parts.next()?;
        return (!name.is_empty() && !name.contains(':') && !name.starts_with('/'))
            .then(|| name.into());
    }
    if path.contains(':') || path == "." || path == "~" {
        return None;
    }
    Some(path.to_owned())
}

pub fn resolve(host: &BlockHost, raw: &str, origin: Origin) -> Option<Target> {
    host.workspace_id.as_ref()?;
    let root = host.worktree.as_deref()?;
    if raw.len() > 8192 {
        return None;
    }
    let raw = raw.trim();
    let raw = raw.strip_prefix('@').unwrap_or(raw);
    if raw.contains("://") {
        return None;
    }
    let decoded;
    let raw = if origin == Origin::Markdown {
        let value = raw.strip_prefix("claudettepath:").unwrap_or(raw);
        decoded = percent_encoding::percent_decode_str(value)
            .decode_utf8()
            .ok()?;
        &*decoded
    } else {
        raw
    };
    let normalized = raw.replace('\\', "/");
    let (path, jump) =
        location(&normalized).map_or((normalized.as_str(), None), |(p, j)| (p, Some(j)));
    if path.starts_with("//") || path.contains(['\0', '\n', '\r']) {
        return None;
    }
    if Path::new(path).is_absolute()
        && claudette::agent_files::looks_like_agent_file(Path::new(path))
    {
        return Some(Target {
            path: path.into(),
            jump,
        });
    }
    let mut path = relative(path, root)?;
    let index = host.files.as_deref();
    if origin == Origin::Markdown
        && !raw.starts_with('/')
        && let Some(dir) = host
            .source
            .as_deref()
            .and_then(|name| name.rsplit_once('/').map(|p| p.0))
    {
        let anchored = format!("{dir}/{path}");
        if index.is_some_and(|i| i.resolve(&anchored).is_some()) {
            path = anchored;
        }
    }
    if let Some(p) = index.and_then(|i| i.resolve(&path)) {
        path = p.to_owned();
    } else if origin != Origin::Tool {
        return None;
    }
    Some(Target { path, jump })
}

impl Target {
    pub fn open(self, ui: &egui::Ui, host: &BlockHost, edited: bool) {
        if let Some(ws) = &host.workspace_id {
            push_intent(
                ui,
                BlockIntent::FileLink {
                    workspace_id: ws.clone(),
                    target: self,
                    edited,
                },
            );
        }
    }

    pub fn action(self, s: &AppState, ws: String, edited: bool) -> Action {
        if edited && let Some(changes) = s.changes.get(&ws) {
            if let Some(g) = &changes.staged {
                for (layer, files) in [
                    (Layer::Unstaged, &g.unstaged),
                    (Layer::Staged, &g.staged),
                    (Layer::Untracked, &g.untracked),
                    (Layer::Committed, &g.committed),
                ] {
                    if let Some(f) = files.iter().find(|f| f.path == self.path) {
                        return Action::OpenDiff {
                            workspace_id: ws,
                            file: f.clone(),
                            layer: Some(layer),
                        };
                    }
                }
            }
            if let Some(Ok(files)) = &changes.files
                && let Some(f) = files.iter().find(|f| f.path == self.path)
            {
                return Action::OpenDiff {
                    workspace_id: ws,
                    file: f.clone(),
                    layer: None,
                };
            }
        }
        match self.jump {
            Some(jump) => Action::OpenFileAt {
                workspace_id: ws,
                path: self.path,
                jump,
            },
            None => Action::OpenFile {
                workspace_id: ws,
                path: self.path,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host() -> BlockHost {
        BlockHost {
            workspace_id: Some("w".into()),
            worktree: Some("/workspace".into()),
            files: Some(std::sync::Arc::new(Index::new(
                [
                    "a/src.rs",
                    "b/src.rs",
                    "doc/space name.md",
                    "main.rs",
                    "src/run.rs",
                ]
                .map(str::to_owned)
                .into(),
            ))),
            ..Default::default()
        }
    }
    #[test]
    fn resolves_exact_names_unique_basenames_and_line_ranges() {
        let h = host();
        for path in [
            "./src/run.rs",
            "@run.rs",
            "RUN.rs",
            "/workspace/src/run.rs",
            "/u/.claudette/workspaces/proj/branch/src/run.rs",
        ] {
            assert_eq!(resolve(&h, path, Origin::Prose).unwrap().path, "src/run.rs");
        }
        let target = resolve(&h, "src/run.rs:3:4-7:22", Origin::Markdown).unwrap();
        assert_eq!(
            target.jump,
            Some(Jump::Select {
                first: 3,
                column: Some(4),
                last: 7,
                end_column: Some(22)
            })
        );
        assert_eq!(
            resolve(&h, "doc/space%20name.md", Origin::Markdown)
                .unwrap()
                .path,
            "doc/space name.md"
        );
        assert!(resolve(&h, "nearly.rs", Origin::Prose).is_none());
        assert!(resolve(&h, "src.rs", Origin::Prose).is_none());
        assert_eq!(resolve(&h, "new.rs", Origin::Tool).unwrap().path, "new.rs");
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn agent_and_workspace_can_use_either_mac_temp_directory_spelling() {
        let mut host = host();
        for (root, tool) in [
            ("/private/tmp/repo", "/tmp/repo/main.rs"),
            (
                "/var/folders/fixture",
                "/private/var/folders/fixture/main.rs",
            ),
        ] {
            host.worktree = Some(root.into());
            assert_eq!(resolve(&host, tool, Origin::Tool).unwrap().path, "main.rs");
        }
        assert!(resolve(&host, "/private/var/folders/fixture2/main.rs", Origin::Tool).is_none());
    }

    #[test]
    fn tool_edits_open_unstaged_before_staged_and_ordinary_references_open_source() {
        use claudette::model::diff::{DiffFile, FileStatus, StagedDiffFiles};
        let mut s = AppState::default();
        let change = DiffFile {
            path: "main.rs".into(),
            status: FileStatus::Modified,
            additions: None,
            deletions: None,
        };
        s.changes.entry("w".into()).or_default().staged = Some(StagedDiffFiles {
            unstaged: vec![change.clone()],
            staged: vec![change],
            committed: vec![],
            untracked: vec![],
        });
        let target = resolve(&host(), "main.rs", Origin::Tool).unwrap();
        assert!(matches!(
            target.clone().action(&s, "w".into(), true),
            Action::OpenDiff {
                layer: Some(Layer::Unstaged),
                ..
            }
        ));
        assert!(matches!(
            target.action(&s, "w".into(), false),
            Action::OpenFile { .. }
        ));
    }

    #[test]
    fn local_links_never_pass_external_paths_or_schemes_to_a_launcher() {
        for path in [
            "../main.rs",
            "doc/../main.rs",
            "//remote/share/main.rs",
            "/other/main.rs",
            "file:///workspace/main.rs",
            "smb://remote/main.rs",
            "javascript:open()",
            "%2e%2e/main.rs",
            ".git/config",
            "//share",
        ] {
            assert!(resolve(&host(), path, Origin::Markdown).is_none(), "{path}");
        }
        assert_eq!(location("C:/dir/name.rs:4").unwrap().0, "C:/dir/name.rs");
    }
}
