//! Find a server without running anything.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::servers::{SERVERS, Server};

/// What the user set for one language in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Override {
    pub enabled: bool,
    /// A path, or a name to look up on `PATH`. Empty: the built-in choice.
    pub command: String,
    /// Empty: what the program needs to speak on stdio.
    pub args: String,
}

impl Default for Override {
    fn default() -> Self {
        Self {
            enabled: true,
            command: String::new(),
            args: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Split arguments at spaces. Quotes keep spaces.
pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => out.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// The arguments a program is known to need.
fn known_args(server: &Server, program: &str) -> Vec<String> {
    let name = Path::new(program).file_stem().and_then(OsStr::to_str);
    let known = server.candidates.iter().find(|c| Some(c.program) == name);
    let args = known.unwrap_or(&server.candidates[0]).args;
    args.iter().map(|a| a.to_string()).collect()
}

/// macOS keeps stand-ins for developer tools in `/usr/bin`. Without the tools
/// they open an installer window.
fn stand_in(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path.parent() == Some(Path::new("/usr/bin"))
        && !Path::new("/Library/Developer/CommandLineTools").exists()
        && !Path::new("/Applications/Xcode.app").exists()
}

/// The major version in a `package.json` of TypeScript.
fn typescript_version(package: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(package.join("package.json")).ok()?;
    let package: serde_json::Value = serde_json::from_str(&text).ok()?;
    let named = package.get("name")?.as_str()? == "typescript";
    let version = package.get("version")?.as_str()?.split('.').next()?;
    version.parse().ok().filter(|_| named)
}

/// Whether this `tsc` can be a server: a program of its own, or the starter
/// script of version 7 or later. Older ones are scripts too.
fn tsc_serves(path: &Path) -> bool {
    use std::io::Read;
    let real = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let mut start = [0; 2];
    let read = std::fs::File::open(&real).and_then(|mut f| f.read_exact(&mut start));
    let shim = real.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        ext.eq_ignore_ascii_case("cmd")
            || ext.eq_ignore_ascii_case("ps1")
            || ext.eq_ignore_ascii_case("bat")
    });
    if read.is_ok() && &start != b"#!" && !shim {
        return true;
    }
    let Some(dir) = real.parent() else {
        return false;
    };
    let packages = [
        dir.join(".."),
        dir.join("node_modules/typescript"),
        dir.join("../typescript"),
    ];
    packages.iter().any(|p| typescript_version(p) >= Some(7))
}

/// Where a server's program may come from.
pub struct Search<'a> {
    pub path: OsString,
    pub worktree: &'a Path,
    /// The project folder: the worktree, or a folder in it.
    pub root: &'a Path,
    /// The worktree's own code may run.
    pub trusted: bool,
}

impl Search<'_> {
    fn inside(&self, path: &Path) -> bool {
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        path.starts_with(self.worktree) || real(path).starts_with(real(self.worktree))
    }

    /// `PATH`, then what the project installed for itself. A program inside
    /// the worktree is the project's code, wherever it was found.
    fn find(&self, program: &str) -> Option<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::env::split_paths(&self.path).collect();
        let bin = if cfg!(windows) { "Scripts" } else { "bin" };
        for project in [self.root, self.worktree] {
            dirs.push(project.join("node_modules/.bin"));
            dirs.push(project.join(".venv").join(bin));
        }
        dirs.retain(|d| d.is_absolute());
        let path = std::env::join_paths(dirs).ok()?;
        let found = which::which_in_all(program, Some(path), self.worktree).ok()?;
        let serves = |p: &PathBuf| program != "tsc" || tsc_serves(p);
        let mut found = found.filter(|p| !stand_in(p) && serves(p));
        found.find(|p| self.trusted || !self.inside(p))
    }

    /// The program to start for `server`.
    pub fn server(&self, server: &Server, user: &Override) -> Option<Found> {
        let args = split_args(&user.args);
        let command = user.command.trim();
        if !command.is_empty() {
            let program = self.find(command)?;
            let args = if args.is_empty() {
                known_args(server, command)
            } else {
                args
            };
            return Some(Found { program, args });
        }
        // The older servers cannot load version 7 of a project's compiler.
        let modern = server.id == "typescript"
            && [self.root, self.worktree]
                .iter()
                .any(|p| typescript_version(&p.join("node_modules/typescript")) >= Some(7));
        let first = server
            .candidates
            .iter()
            .filter(|c| modern && c.program == "tsc");
        first.chain(server.candidates).find_map(|c| {
            let program = self.find(c.program)?;
            let args = if args.is_empty() {
                known_args(server, c.program)
            } else {
                args.clone()
            };
            Some(Found { program, args })
        })
    }
}

/// Which servers are installed, for Settings: each id with its program.
pub fn installed(
    path: OsString,
    user: impl Fn(&str) -> Override,
) -> Vec<(&'static str, Option<PathBuf>)> {
    let nowhere = PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }).join("nonexistent");
    let search = Search {
        path,
        worktree: &nowhere,
        root: &nowhere,
        trusted: false,
    };
    let found = |s: &'static Server| (s.id, search.server(s, &user(s.id)).map(|f| f.program));
    SERVERS.iter().map(found).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::servers::by_id;

    fn program(dir: &Path, name: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        });
        std::fs::write(&path, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn arguments_keep_quoted_spaces() {
        assert_eq!(
            split_args(r#" --a "b c" d'e f' '' "#),
            ["--a", "b c", "de f", ""]
        );
        assert!(split_args("  ").is_empty());
    }

    #[test]
    fn an_untrusted_worktree_never_provides_the_program() {
        let temp = tempfile::tempdir().unwrap();
        let tree = temp.path().join("tree");
        let own = program(
            &tree.join("node_modules/.bin"),
            "typescript-language-server",
        );
        let on_path = tree.join("tools");
        #[cfg_attr(not(unix), allow(unused_variables))]
        let second = program(&on_path, "vtsls");
        let ts = by_id("typescript").unwrap();
        let mut search = Search {
            path: on_path.into_os_string(),
            worktree: &tree,
            root: &tree,
            trusted: false,
        };
        let user = Override::default();
        assert_eq!(search.server(ts, &user), None);
        // Naming it in Settings does not get around that.
        let named = Override {
            command: own.to_string_lossy().into_owned(),
            ..Override::default()
        };
        assert_eq!(search.server(ts, &named), None);
        // Nor does a link from outside.
        #[cfg(unix)]
        {
            let out = temp.path().join("out");
            std::fs::create_dir(&out).unwrap();
            std::os::unix::fs::symlink(&second, out.join("tsgo")).unwrap();
            search.path = out.into_os_string();
            assert_eq!(search.server(ts, &user), None);
        }
        search.trusted = true;
        let found = search.server(ts, &user).unwrap();
        assert_eq!(
            (found.program, &*found.args),
            (own, &["--stdio".to_owned()][..])
        );
    }

    #[test]
    fn the_users_command_and_arguments_win() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        program(&bin, "pylsp");
        let custom = program(&temp.path().join("my tools"), "pyright-langserver");
        let tree = temp.path().join("tree");
        let search = Search {
            path: bin.into_os_string(),
            worktree: &tree,
            root: &tree,
            trusted: true,
        };
        let python = by_id("python").unwrap();
        let mut user = Override::default();
        let found = search.server(python, &user).unwrap();
        assert!(
            found
                .program
                .ends_with(if cfg!(windows) { "pylsp.exe" } else { "pylsp" })
        );
        assert!(found.args.is_empty());
        user.command = custom.to_string_lossy().into_owned();
        assert_eq!(search.server(python, &user).unwrap().args, ["--stdio"]);
        user.args = "--stdio --verbose".into();
        assert_eq!(
            search.server(python, &user).unwrap().args,
            ["--stdio", "--verbose"]
        );
        user.command = "gone".into();
        assert_eq!(search.server(python, &user), None);
    }

    #[test]
    fn only_a_compiler_that_is_a_server_is_used_and_first_where_it_must_be() {
        let temp = tempfile::tempdir().unwrap();
        let (tree, bin) = (temp.path().join("tree"), temp.path().join("bin"));
        let root = tree.join("web");
        let old = program(&bin, "typescript-language-server");
        let package = root.join("node_modules/typescript");
        let tsc = program(&package.join("bin"), "tsc");
        std::fs::write(&tsc, "#!/usr/bin/env node").unwrap();
        let shims = root.join("node_modules/.bin");
        std::fs::create_dir_all(&shims).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&tsc, shims.join("tsc")).unwrap();
        let version = |v: &str| {
            let text = format!(r#"{{ "name": "typescript", "version": "{v}" }}"#);
            std::fs::write(package.join("package.json"), text).unwrap();
        };
        let search = |path: &Path| {
            let search = Search {
                path: path.into(),
                worktree: &tree,
                root: &root,
                trusted: true,
            };
            search.server(by_id("typescript").unwrap(), &Override::default())
        };
        version("5.9.2");
        assert_eq!(search(&bin).unwrap().program, old);
        assert_eq!(search(&temp.path().join("none")), None);
        version("7.0.2");
        #[cfg(unix)]
        {
            let found = search(&bin).unwrap();
            assert_eq!(found.program, shims.join("tsc"));
            assert_eq!(found.args, ["--lsp", "--stdio"]);
        }
    }
}
