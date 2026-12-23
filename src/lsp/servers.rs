//! The language servers Claudette knows how to start. Nothing here is ever
//! installed or downloaded: a server is used when it is already on the
//! workspace's `PATH`, or when the user named one in Settings.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// One program that can serve a language, and how to start it on stdio.
#[derive(Debug, PartialEq, Eq)]
pub struct Candidate {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

#[derive(Debug)]
pub struct Server {
    /// Stable: the key in the user's settings.
    pub id: &'static str,
    /// What Settings calls it. A name, so it is not translated.
    pub label: &'static str,
    /// In order of preference.
    pub candidates: &'static [Candidate],
    /// How to get the first choice.
    pub install: &'static str,
    /// File extension and the protocol's language id.
    pub files: &'static [(&'static str, &'static str)],
    /// A folder with one of these is a project. The outermost one counts.
    pub markers: &'static [&'static str],
}

const fn c(program: &'static str, args: &'static [&'static str]) -> Candidate {
    Candidate { program, args }
}

const STDIO: &[&str] = &["--stdio"];

const fn s(
    id: &'static str,
    label: &'static str,
    candidates: &'static [Candidate],
    install: &'static str,
    files: &'static [(&'static str, &'static str)],
    markers: &'static [&'static str],
) -> Server {
    Server {
        id,
        label,
        candidates,
        install,
        files,
        markers,
    }
}

pub const SERVERS: &[Server] = &[
    s(
        "rust",
        "Rust",
        &[c("rust-analyzer", &[])],
        "rustup component add rust-analyzer",
        &[("rs", "rust")],
        &["Cargo.toml", "rust-project.json"],
    ),
    s(
        "typescript",
        "TypeScript, JavaScript",
        &[
            c("typescript-language-server", STDIO),
            c("vtsls", STDIO),
            // From version 7 on, the compiler is a server.
            c("tsc", &["--lsp", "--stdio"]),
            c("tsgo", &["--lsp", "--stdio"]),
        ],
        "npm install -g typescript-language-server typescript",
        &[
            ("ts", "typescript"),
            ("mts", "typescript"),
            ("cts", "typescript"),
            ("tsx", "typescriptreact"),
            ("js", "javascript"),
            ("mjs", "javascript"),
            ("cjs", "javascript"),
            ("jsx", "javascriptreact"),
        ],
        &["tsconfig.json", "jsconfig.json", "package.json"],
    ),
    s(
        "python",
        "Python",
        &[
            c("basedpyright-langserver", STDIO),
            c("pyright-langserver", STDIO),
            c("ty", &["server"]),
            c("pylsp", &[]),
            c("jedi-language-server", &[]),
            c("ruff", &["server"]),
        ],
        "uv tool install basedpyright",
        &[("py", "python"), ("pyi", "python"), ("pyw", "python")],
        &[
            "pyproject.toml",
            "pyrightconfig.json",
            "setup.py",
            "requirements.txt",
        ],
    ),
    s(
        "go",
        "Go",
        &[c("gopls", &[])],
        "go install golang.org/x/tools/gopls@latest",
        &[("go", "go"), ("mod", "go.mod"), ("work", "go.work")],
        &["go.work", "go.mod"],
    ),
    s(
        "c",
        "C, C++, Objective-C",
        &[c("clangd", &[])],
        "https://clangd.llvm.org/installation",
        &[
            ("c", "c"),
            ("h", "c"),
            ("cc", "cpp"),
            ("cpp", "cpp"),
            ("cxx", "cpp"),
            ("hh", "cpp"),
            ("hpp", "cpp"),
            ("hxx", "cpp"),
            ("m", "objective-c"),
            ("mm", "objective-cpp"),
            ("cu", "cuda"),
        ],
        &["compile_commands.json", ".clangd", "compile_flags.txt"],
    ),
    s(
        "lua",
        "Lua",
        &[c("lua-language-server", &[]), c("emmylua_ls", &[])],
        "https://luals.github.io/#install",
        &[("lua", "lua")],
        &[".luarc.json", ".luarc.jsonc"],
    ),
    s(
        "nix",
        "Nix",
        &[c("nixd", &[]), c("nil", &[])],
        "nix profile install nixpkgs#nixd",
        &[("nix", "nix")],
        &["flake.nix"],
    ),
    s(
        "zig",
        "Zig",
        &[c("zls", &[])],
        "https://zigtools.org/zls/install",
        &[("zig", "zig"), ("zon", "zig")],
        &["build.zig"],
    ),
    s(
        "swift",
        "Swift",
        &[c("sourcekit-lsp", &[])],
        "https://www.swift.org/install",
        &[("swift", "swift")],
        &["Package.swift"],
    ),
    s(
        "java",
        "Java",
        &[c("jdtls", &[])],
        "https://github.com/eclipse-jdtls/eclipse.jdt.ls",
        &[("java", "java")],
        &[
            "settings.gradle",
            "settings.gradle.kts",
            "pom.xml",
            "build.gradle",
        ],
    ),
    s(
        "kotlin",
        "Kotlin",
        &[c("kotlin-lsp", STDIO), c("kotlin-language-server", &[])],
        "https://github.com/Kotlin/kotlin-lsp",
        &[("kt", "kotlin"), ("kts", "kotlin")],
        &["settings.gradle", "settings.gradle.kts", "pom.xml"],
    ),
    s(
        "csharp",
        "C#",
        &[c("csharp-ls", &[]), c("OmniSharp", &["-lsp"])],
        "dotnet tool install --global csharp-ls",
        &[("cs", "csharp")],
        &[],
    ),
    s(
        "ruby",
        "Ruby",
        &[c("ruby-lsp", &[]), c("solargraph", &["stdio"])],
        "gem install ruby-lsp",
        &[("rb", "ruby")],
        &["Gemfile"],
    ),
    s(
        "php",
        "PHP",
        &[
            c("intelephense", STDIO),
            c("phpactor", &["language-server"]),
        ],
        "npm install -g intelephense",
        &[("php", "php")],
        &["composer.json"],
    ),
    s(
        "elixir",
        "Elixir",
        &[c("elixir-ls", &[]), c("expert", STDIO), c("nextls", STDIO)],
        "https://github.com/elixir-lsp/elixir-ls",
        &[("ex", "elixir"), ("exs", "elixir")],
        &["mix.exs"],
    ),
    s(
        "haskell",
        "Haskell",
        &[
            c("haskell-language-server-wrapper", &["--lsp"]),
            c("haskell-language-server", &["--lsp"]),
        ],
        "ghcup install hls",
        &[("hs", "haskell"), ("lhs", "literate haskell")],
        &["cabal.project", "stack.yaml", "hie.yaml"],
    ),
    s(
        "ocaml",
        "OCaml",
        &[c("ocamllsp", &[])],
        "opam install ocaml-lsp-server",
        &[("ml", "ocaml"), ("mli", "ocaml.interface")],
        &["dune-project"],
    ),
    s(
        "scala",
        "Scala",
        &[c("metals", &[])],
        "cs install metals",
        &[("scala", "scala"), ("sc", "scala")],
        &["build.sbt", "build.sc"],
    ),
    s(
        "dart",
        "Dart",
        &[c("dart", &["language-server", "--protocol=lsp"])],
        "https://dart.dev/get-dart",
        &[("dart", "dart")],
        &["pubspec.yaml"],
    ),
    s(
        "bash",
        "Shell script",
        &[c("bash-language-server", &["start"])],
        "npm install -g bash-language-server",
        &[("sh", "shellscript"), ("bash", "shellscript")],
        &[],
    ),
    s(
        "terraform",
        "Terraform",
        &[c("terraform-ls", &["serve"]), c("tofu-ls", &["serve"])],
        "https://github.com/hashicorp/terraform-ls",
        &[("tf", "terraform"), ("tfvars", "terraform-vars")],
        &[],
    ),
    s(
        "css",
        "CSS",
        &[
            c("vscode-css-language-server", STDIO),
            c("vscode-css-languageserver", STDIO),
        ],
        "npm install -g vscode-langservers-extracted",
        &[("css", "css"), ("scss", "scss"), ("less", "less")],
        &[],
    ),
    s(
        "html",
        "HTML",
        &[
            c("vscode-html-language-server", STDIO),
            c("vscode-html-languageserver", STDIO),
        ],
        "npm install -g vscode-langservers-extracted",
        &[("html", "html"), ("htm", "html")],
        &[],
    ),
    s(
        "json",
        "JSON",
        &[
            c("vscode-json-language-server", STDIO),
            c("vscode-json-languageserver", STDIO),
        ],
        "npm install -g vscode-langservers-extracted",
        &[("json", "json"), ("jsonc", "jsonc")],
        &[],
    ),
    s(
        "yaml",
        "YAML",
        &[c("yaml-language-server", STDIO)],
        "npm install -g yaml-language-server",
        &[("yaml", "yaml"), ("yml", "yaml")],
        &[],
    ),
    s(
        "toml",
        "TOML",
        &[c("taplo", &["lsp", "stdio"]), c("tombi", &["lsp"])],
        "cargo install --features lsp --locked taplo-cli",
        &[("toml", "toml")],
        &[],
    ),
    s(
        "svelte",
        "Svelte",
        &[c("svelteserver", STDIO)],
        "npm install -g svelte-language-server",
        &[("svelte", "svelte")],
        &["svelte.config.js", "package.json"],
    ),
];

/// The server for a file, and the file's language id.
pub fn for_path(path: &str) -> Option<(&'static Server, &'static str)> {
    let name = path.rsplit(['/', '\\']).next()?;
    let (_, ext) = name.rsplit_once('.')?;
    SERVERS.iter().find_map(|s| {
        let (_, id) = s.files.iter().find(|f| f.0.eq_ignore_ascii_case(ext))?;
        Some((s, *id))
    })
}

pub fn by_id(id: &str) -> Option<&'static Server> {
    SERVERS.iter().find(|s| s.id == id)
}

/// The folder the server should call its project: the outermost one between
/// the worktree and the file that has a marker, or the worktree.
pub fn project_root(server: &Server, worktree: &Path, file: &str) -> PathBuf {
    let mut dir = worktree.to_path_buf();
    let folders = Path::new(file).parent().unwrap_or(Path::new(""));
    let mut inner = folders.components();
    loop {
        if server.markers.iter().any(|m| dir.join(m).is_file()) {
            return dir;
        }
        match inner.next() {
            Some(part) => dir.push(part),
            None => return worktree.to_path_buf(),
        }
    }
}

/// `initializationOptions`.
pub fn options(server: &Server) -> Value {
    match server.id {
        // Its own target folder: a `cargo check` after each save would
        // otherwise hold the build lock an agent in this worktree needs.
        "rust" => json!({ "cargo": { "targetDir": true } }),
        // Without the option the server installs type packages by itself.
        "typescript" => json!({
            "hostInfo": "claudette",
            "disableAutomaticTypingAcquisition": true,
        }),
        _ => Value::Null,
    }
}

/// The answer to `workspace/configuration` for one section.
pub fn configuration(server: &Server, root: &Path, section: &str) -> Value {
    match (server.id, section) {
        ("rust", "rust-analyzer") => options(server),
        ("python", "python") => {
            let python = if cfg!(windows) {
                ".venv/Scripts/python.exe"
            } else {
                ".venv/bin/python"
            };
            let python = root.join(python);
            if python.is_file() {
                json!({ "pythonPath": python })
            } else {
                Value::Null
            }
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_file_type_has_one_server() {
        let mut seen = HashSet::new();
        for (ext, _) in SERVERS.iter().flat_map(|s| s.files) {
            assert!(seen.insert(ext), "{ext} twice");
        }
        let ids: HashSet<_> = SERVERS.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), SERVERS.len());
        assert!(SERVERS.iter().all(|s| !s.candidates.is_empty()));
        let id = |p| for_path(p).map(|(s, l)| (s.id, l));
        assert_eq!(id("src/App.TSX"), Some(("typescript", "typescriptreact")));
        assert_eq!(id("go.mod"), Some(("go", "go.mod")));
        assert_eq!(id("Makefile"), None);
        assert_eq!(id("dir.rs/notes"), None);
    }

    #[test]
    fn the_project_is_the_outermost_folder_with_a_marker() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("app/crates/a/src")).unwrap();
        let rust = by_id("rust").unwrap();
        let file = "app/crates/a/src/lib.rs";
        assert_eq!(project_root(rust, root, file), root);
        std::fs::write(root.join("app/crates/a/Cargo.toml"), "").unwrap();
        assert_eq!(project_root(rust, root, file), root.join("app/crates/a"));
        std::fs::write(root.join("app/Cargo.toml"), "").unwrap();
        assert_eq!(project_root(rust, root, file), root.join("app"));
    }
}
