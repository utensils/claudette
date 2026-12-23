//! Stateful native scanners and data-only plugin rules for syntax highlighting.
//!
//! Each line is scanned once, byte by byte, into contiguous [`Span`]s that
//! cover it exactly. Multi-line constructs (block comments, triple-quoted and
//! raw strings, template literals, Markdown fences, HTML comments and tags,
//! YAML block scalars) and bracket nesting depth carry across lines in a tiny
//! `Copy` [`LineState`], so callers can cache the state at each line start and
//! stop re-tokenizing once an edited line's end state matches the cached one.
//!
//! [`style`] maps a [`Kind`] onto the `--syntax-*` theme tokens for either
//! surface: the file viewer ([`Flavor::Editor`]) or chat code blocks
//! ([`Flavor::Markdown`]).
//!
//! Every syntax delimiter is ASCII, and the scanners only stop on ASCII bytes
//! or after whole UTF-8 characters, so span offsets always land on char
//! boundaries.

use egui::Color32;

use crate::theme::ThemeTokens;

mod code;
mod data;
pub mod grammars;
mod markdown;
mod scan;
mod shiki;
mod web;

use code::*;
use data::*;
use markdown::*;
use scan::*;
pub use shiki::tokenize_shiki;
use web::*;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    TypeScript,
    Json,
    Toml,
    Yaml,
    Css,
    Html,
    Markdown,
    Shell,
    Nix,
    Python,
    Go,
    Sql,
    C,
    Generic,
    Plugin(u8),
    /// Only in code blocks: the editor has no patch language.
    Diff,
    Plain,
}

impl Lang {
    /// File path, file name (Makefile, Dockerfile, .bashrc, flake.lock,
    /// Cargo.lock→Toml), extension, or a fence info string ("rust", "ts",
    /// "sh", "console", "jsonc", "yml"...).
    pub fn from_hint(hint: &str) -> Self {
        let h = hint.trim().trim_start_matches('{');
        let token = h
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{' | '}'))
            .next()
            .unwrap_or("");
        if matches!(token, "diff" | "patch") {
            return Self::Diff;
        }
        Self::from_path(token)
    }

    /// A real path can contain spaces, commas and braces that delimit
    /// options in a Markdown code fence. Keep those characters intact.
    pub fn from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        let name = lower.rsplit(['/', '\\']).next().unwrap_or("");
        let bare = name.trim_start_matches('.');
        if let Some(lang) = Self::from_file_name(bare) {
            return lang;
        }
        let ext = bare.rsplit_once('.').map_or(bare, |(_, e)| e);
        let lang = Self::from_ext(ext);
        match lang {
            Lang::Plain | Lang::Generic => grammars::lookup(name).unwrap_or(lang),
            _ => lang,
        }
    }

    fn from_file_name(name: &str) -> Option<Self> {
        let lang = match name {
            "makefile" | "gnumakefile" | "justfile" | "bashrc" | "bash_profile" | "bash_logout"
            | "zshrc" | "zshenv" | "zprofile" | "zlogin" | "profile" | "envrc" | "env"
            | "pkgbuild" | "apkbuild" => Lang::Shell,
            "cargo.lock" | "poetry.lock" | "uv.lock" | "pdm.lock" | "pipfile" | "gitconfig"
            | "editorconfig" => Lang::Toml,
            "flake.lock" | "bun.lock" | "deno.lock" | "composer.lock" | "babelrc" | "eslintrc"
            | "prettierrc" | "swcrc" => Lang::Json,
            "yarn.lock" | "clang-format" | "clangd" => Lang::Yaml,
            "gemfile" | "rakefile" | "podfile" | "vagrantfile" | "brewfile" | "build"
            | "workspace" | "build.bazel" | "workspace.bazel" => Lang::Python,
            "go.mod" | "go.sum" | "go.work" => Lang::Go,
            "cmakelists.txt" => Lang::Generic,
            _ if name.starts_with("dockerfile")
                || name.starts_with("containerfile")
                || name.starts_with("env.") =>
            {
                Lang::Shell
            }
            _ => return None,
        };
        Some(lang)
    }

    fn from_ext(ext: &str) -> Self {
        match ext {
            "rs" | "rust" => Lang::Rust,
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "typescript"
            | "javascript" | "node" => Lang::TypeScript,
            "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" | "webmanifest" => {
                Lang::Json
            }
            "toml" | "ini" | "cfg" => Lang::Toml,
            "yaml" | "yml" => Lang::Yaml,
            "css" | "scss" | "sass" | "less" | "pcss" | "postcss" => Lang::Css,
            "html" | "htm" | "xhtml" | "xml" | "svg" | "vue" | "svelte" | "astro" | "plist"
            | "xsd" | "xsl" | "xslt" | "rss" | "atom" | "csproj" | "storyboard" | "xib" => {
                Lang::Html
            }
            "md" | "markdown" | "mdx" | "mkd" => Lang::Markdown,
            "sh" | "bash" | "zsh" | "fish" | "ksh" | "shell" | "console" | "shellscript"
            | "shellsession" | "terminal" | "ps1" | "psm1" | "powershell" | "mk" | "env"
            | "envrc" | "dockerfile" | "makefile" | "conf" => Lang::Shell,
            "nix" => Lang::Nix,
            "py" | "python" | "pyi" | "pyw" | "rb" | "ruby" | "bzl" | "star" | "starlark" => {
                Lang::Python
            }
            "go" | "golang" => Lang::Go,
            "sql" | "psql" | "pgsql" | "mysql" | "sqlite" | "plsql" | "tsql" => Lang::Sql,
            "c" | "h" | "cpp" | "cc" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "ino" | "m"
            | "mm" | "objc" | "objective-c" | "objectivec" | "cuda" | "cu" | "metal" => Lang::C,
            "java" | "kt" | "kts" | "kotlin" | "swift" | "cs" | "csharp" | "c#" | "zig"
            | "dart" | "scala" | "sc" | "php" | "lua" | "groovy" | "gradle" | "proto" | "d"
            | "v" | "hx" => Lang::Generic,
            _ => Lang::Plain,
        }
    }

    fn slash_comments(self) -> bool {
        matches!(
            self,
            Lang::Rust | Lang::TypeScript | Lang::Go | Lang::C | Lang::Generic | Lang::Json
        )
    }

    fn block_comments(self) -> bool {
        matches!(
            self,
            Lang::Rust
                | Lang::TypeScript
                | Lang::Go
                | Lang::C
                | Lang::Generic
                | Lang::Nix
                | Lang::Sql
                | Lang::Css
                | Lang::Json
        )
    }

    fn triple_quotes(self) -> bool {
        matches!(self, Lang::Python | Lang::Generic | Lang::Toml)
    }
}

/// Opaque per-line-start tokenizer state (multi-line constructs + bracket
/// depth). Cheap `Copy`, `Eq` so callers can stop re-tokenizing once the end
/// state of an edited line matches the cached one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LineState {
    mode: Mode,
    /// Mode payload: nesting depth, quote byte, `#` count, fence length,
    /// pending embed, or YAML indent (see [`Mode`]).
    aux: u8,
    /// Second payload byte: raw-string flag or fence byte.
    aux2: u8,
    /// Open-bracket nesting depth, saturating.
    depth: u8,
    /// HTML `<script>` / `<style>` body being tokenized as another language.
    embed: Embed,
}

impl LineState {
    /// The next line starts inside a string or a comment.
    pub fn inside(&self) -> bool {
        matches!(
            self.mode,
            Mode::BlockComment
                | Mode::HtmlComment
                | Mode::Str
                | Mode::Triple
                | Mode::RawStr
                | Mode::NixIndented
                | Mode::Heredoc
        )
    }

    fn reset_mode(&mut self) {
        self.mode = Mode::Normal;
        self.aux = 0;
        self.aux2 = 0;
    }

    fn set(&mut self, mode: Mode, aux: u8, aux2: u8) {
        self.mode = mode;
        self.aux = aux;
        self.aux2 = aux2;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum Mode {
    #[default]
    Normal,
    /// TextMate begin/end pair. The rule index is in aux.
    Plugin,
    /// `/* … */`; `aux` = nesting depth (Rust nests).
    BlockComment,
    /// `<!-- … -->` in HTML and Markdown.
    HtmlComment,
    /// A single-quote-delimited string; `aux` = quote byte, `aux2` = raw.
    Str,
    /// `"""` / `'''`; `aux` = quote byte, `aux2` = raw.
    Triple,
    /// Rust `r#"…"#`; `aux` = `#` count.
    RawStr,
    /// Nix `''…''`.
    NixIndented,
    /// Markdown fence; `aux` = fence length, `aux2` = fence byte.
    Fence,
    /// Inside an HTML start/end tag; `aux` = embed to enter at `>` (1 script, 2 style).
    Tag,
    /// YAML `|` / `>` block scalar; `aux` = indent of the owning line.
    YamlBlock,
    /// Shell heredoc body; `aux` = hash of the terminator, `aux2` = its length.
    Heredoc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum Embed {
    #[default]
    None,
    Script,
    Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
    Function,
    Type,
    Variable,
    Operator,
    Delimiter,
    Bracket(u8),
    Tag,
    Attribute,
    Escape,
}

/// Byte offsets into the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

/// Tokenize one line (no trailing '\n'). Spans are contiguous, non-empty,
/// sorted, and cover the whole line exactly. Adjacent spans of identical kind
/// are merged. Updates `state` to the state at the start of the next line.
pub fn tokenize_line(line: &str, lang: Lang, state: &mut LineState) -> Vec<Span> {
    let mut tk = Tk::new(line, *state);
    match lang {
        Lang::Plain | Lang::Diff => {}
        Lang::Plugin(index) => grammars::scan(index, &mut tk),
        Lang::Json => json(&mut tk),
        Lang::Toml => toml(&mut tk),
        Lang::Yaml => yaml(&mut tk),
        Lang::Css => css(&mut tk),
        Lang::Html => html(&mut tk),
        Lang::Markdown => markdown(&mut tk),
        _ => code(&mut tk, lang),
    }
    let n = tk.n();
    tk.emit(n, Kind::Plain);
    *state = tk.st;
    tk.out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    /// The file viewer
    Editor,
    /// Chat markdown code blocks
    Markdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub color: Color32,
    pub italic: bool,
}

/// Bracket-pair colorization palette for dark themes. Deliberately not a
/// theme token.
const EDITOR_BRACKETS_DARK: [Color32; 3] = [
    Color32::from_rgb(0xFF, 0xD7, 0x00),
    Color32::from_rgb(0xDA, 0x70, 0xD6),
    Color32::from_rgb(0x17, 0x9F, 0xFF),
];

/// Bracket-pair palette for light themes.
const EDITOR_BRACKETS_LIGHT: [Color32; 3] = [
    Color32::from_rgb(0x04, 0x31, 0xFA),
    Color32::from_rgb(0x31, 0x93, 0x31),
    Color32::from_rgb(0x7B, 0x38, 0x14),
];

/// Stands for every colour that [`style`] gives code outside the editor.
pub fn palette(t: &ThemeTokens) -> u64 {
    let c = &t.c;
    egui::util::hash([
        c.text_primary,
        c.syntax_comment,
        c.syntax_string,
        c.syntax_number,
        c.syntax_keyword,
        c.syntax_function,
        c.syntax_type,
        c.syntax_variable,
        c.syntax_operator,
    ])
}

pub fn style(kind: Kind, lang: Lang, flavor: Flavor, t: &ThemeTokens) -> Style {
    let c = &t.c;
    let color = match flavor {
        // Chat code colouring: no italics anywhere.
        Flavor::Markdown => match kind {
            Kind::Plain => c.text_primary,
            Kind::Comment => c.syntax_comment,
            Kind::String | Kind::Escape => c.syntax_string,
            Kind::Number => c.syntax_number,
            // `support.type.property-name` is listed under keyword.
            Kind::Keyword | Kind::Attribute => c.syntax_keyword,
            Kind::Function => c.syntax_function,
            Kind::Type | Kind::Tag => c.syntax_type,
            Kind::Variable => c.syntax_variable,
            Kind::Operator | Kind::Delimiter | Kind::Bracket(_) => c.syntax_operator,
        },
        // Editor colouring (Monarch-style grammars).
        Flavor::Editor => match kind {
            Kind::Plain => c.text_primary,
            Kind::Comment => {
                return Style {
                    color: c.syntax_comment,
                    italic: true,
                };
            }
            Kind::Keyword => c.syntax_keyword,
            Kind::String => c.syntax_string,
            Kind::Escape => c.syntax_operator,
            // TextMate emits constant.numeric. The editor colours it as a constant,
            // code blocks use --syntax-number.
            Kind::Number if matches!(lang, Lang::Plugin(_)) => {
                if t.dark {
                    Color32::from_rgb(0x56, 0x9c, 0xd6)
                } else {
                    Color32::from_rgb(0xdd, 0x00, 0x00)
                }
            }
            Kind::Number => c.syntax_number,
            Kind::Bracket(d) => {
                let palette = if t.dark {
                    &EDITOR_BRACKETS_DARK
                } else {
                    &EDITOR_BRACKETS_LIGHT
                };
                palette[usize::from(d % 3)]
            }
            // Monarch grammars don't emit function tokens; markdown links
            // are `string.link`.
            Kind::Function => match lang {
                Lang::Markdown => c.syntax_string,
                Lang::Plugin(_) => c.syntax_function,
                _ => c.text_primary,
            },
            // Only the TS grammar (and the markup/data ones) emit `type`.
            Kind::Type => match lang {
                Lang::Rust
                | Lang::Go
                | Lang::C
                | Lang::Generic
                | Lang::Python
                | Lang::Shell
                | Lang::Nix
                | Lang::Sql => c.text_primary,
                _ => c.syntax_type,
            },
            Kind::Variable | Kind::Attribute => c.syntax_variable,
            // Rust leaves operators (and `;` `.` `::`, which the Rust tokenizer emits
            // as Operator) uncolored in the editor.
            Kind::Operator => match lang {
                Lang::Rust => c.text_primary,
                _ => c.syntax_operator,
            },
            Kind::Delimiter => c.syntax_operator,
            Kind::Tag => c.syntax_type,
        },
    };
    Style {
        color,
        italic: false,
    }
}

/// Convenience used by markdown: owned (Kind, text) pieces.
pub fn highlight_line(line: &str, lang: Lang, state: &mut LineState) -> Vec<(Kind, String)> {
    tokenize_shiki(line, lang, state)
        .into_iter()
        .map(|s| (s.kind, line.get(s.start..s.end).unwrap_or("").to_string()))
        .collect()
}

// ---------------------------------------------------------------------------
// Keywords (sorted by byte order for binary search; a test enforces it)
// ---------------------------------------------------------------------------

#[rustfmt::skip]
const RUST_KW: &[&str] = &[
    "Err", "None", "Ok", "Option", "Self", "Some", "abstract", "as", "async", "await", "become",
    "bool", "box", "break", "c_char", "c_double", "c_float", "c_int", "c_long", "c_longlong",
    "c_schar", "c_short", "c_uchar", "c_uint", "c_ulong", "c_ulonglong", "c_ushort", "c_void",
    "char", "const", "continue", "crate", "do", "dyn", "else", "enum", "extern", "f32", "f64",
    "false", "final", "fn", "for", "i128", "i16", "i32", "i64", "i8", "if", "impl", "in", "isize",
    "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "str", "struct", "super", "trait", "true", "try", "type", "typeof",
    "u128", "u16", "u32", "u64", "u8", "union", "unsafe", "unsized", "use", "usize", "virtual",
    "where", "while", "yield",
];

#[rustfmt::skip]
const TS_KW: &[&str] = &[
    "abstract", "any", "as", "asserts", "async", "await", "bigint", "boolean", "break", "case",
    "catch", "class", "const", "constructor", "continue", "debugger", "declare", "default",
    "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for", "from",
    "function", "get", "global", "if", "implements", "import", "in", "infer", "instanceof",
    "interface", "is", "keyof", "let", "module", "namespace", "never", "new", "null", "number",
    "object", "of", "out", "override", "package", "private", "protected", "public", "readonly",
    "require", "return", "satisfies", "set", "static", "string", "super", "switch", "symbol",
    "this", "throw", "true", "try", "type", "typeof", "undefined", "unique", "unknown", "using",
    "var", "void", "while", "with", "yield",
];

#[rustfmt::skip]
const GO_KW: &[&str] = &[
    "any", "bool", "break", "byte", "case", "chan", "complex128", "complex64", "const", "continue",
    "default", "defer", "else", "error", "fallthrough", "false", "float32", "float64", "for",
    "func", "go", "goto", "if", "import", "int", "int16", "int32", "int64", "int8", "interface",
    "iota", "map", "nil", "package", "range", "return", "rune", "select", "string", "struct",
    "switch", "true", "type", "uint", "uint16", "uint32", "uint64", "uint8", "uintptr", "var",
];

#[rustfmt::skip]
const C_KW: &[&str] = &[
    "NO", "NULL", "YES", "alignas", "alignof", "asm", "auto", "bool", "break", "case", "catch",
    "char", "char16_t", "char32_t", "class", "const", "const_cast", "consteval", "constexpr",
    "continue", "decltype", "default", "delete", "do", "double", "dynamic_cast", "else", "enum",
    "explicit", "export", "extern", "false", "final", "float", "for", "friend", "goto", "id", "if",
    "inline", "int", "int16_t", "int32_t", "int64_t", "int8_t", "long", "mutable", "namespace",
    "new", "nil", "noexcept", "nullptr", "operator", "override", "private", "protected", "public",
    "register", "reinterpret_cast", "restrict", "return", "self", "short", "signed", "size_t",
    "sizeof", "ssize_t", "static", "static_assert", "static_cast", "struct", "super", "switch",
    "template", "this", "thread_local", "throw", "true", "try", "typedef", "typeid", "typename",
    "uint16_t", "uint32_t", "uint64_t", "uint8_t", "uintptr_t", "union", "unsigned", "using",
    "virtual", "void", "volatile", "wchar_t", "while",
];

/// Union for Java, Kotlin, Swift, C#, Zig, Dart, Scala, PHP and Lua.
#[rustfmt::skip]
const GENERIC_KW: &[&str] = &[
    "Self", "abstract", "actor", "and", "as", "assert", "async", "await", "base", "bool",
    "boolean", "break", "byte", "case", "catch", "char", "class", "comptime", "const",
    "constructor", "continue", "data", "def", "default", "defer", "deinit", "delegate", "do",
    "double", "dynamic", "echo", "else", "elseif", "end", "enum", "errdefer", "export", "extends",
    "extension", "extern", "false", "fileprivate", "final", "finally", "float", "fn", "for",
    "foreach", "fun", "func", "function", "get", "guard", "if", "impl", "implements", "import",
    "in", "init", "inline", "instanceof", "int", "interface", "internal", "is", "lateinit", "let",
    "local", "long", "match", "module", "mut", "namespace", "native", "new", "nil", "not", "null",
    "object", "open", "operator", "or", "out", "override", "package", "private", "protected",
    "pub", "public", "readonly", "record", "repeat", "require", "return", "sealed", "self", "set",
    "short", "static", "string", "struct", "super", "suspend", "switch", "synchronized", "then",
    "this", "throw", "throws", "trait", "transient", "true", "try", "typealias", "typeof",
    "undefined", "unreachable", "until", "use", "using", "val", "var", "virtual", "void",
    "volatile", "when", "where", "while", "with", "yield",
];

#[rustfmt::skip]
const PY_KW: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case", "class",
    "cls", "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
    "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise",
    "return", "self", "try", "while", "with", "yield",
];

#[rustfmt::skip]
const SHELL_KW: &[&str] = &[
    "alias", "bg", "bind", "break", "builtin", "case", "cd", "command", "continue", "declare",
    "do", "done", "echo", "elif", "else", "esac", "eval", "exec", "exit", "export", "false", "fg",
    "fi", "for", "function", "getopts", "hash", "if", "in", "jobs", "kill", "let", "local", "popd",
    "printf", "pushd", "pwd", "read", "readonly", "return", "select", "set", "shift", "source",
    "sudo", "test", "then", "time", "trap", "true", "type", "typeset", "ulimit", "umask",
    "unalias", "unset", "until", "wait", "while",
];

#[rustfmt::skip]
const NIX_KW: &[&str] = &[
    "abort", "assert", "baseNameOf", "builtins", "derivation", "dirOf", "else", "false",
    "fetchTarball", "if", "import", "in", "inherit", "isNull", "let", "map", "null", "or", "rec",
    "removeAttrs", "then", "throw", "toString", "true", "with",
];

/// Lowercase; SQL matching is ASCII case-insensitive.
#[rustfmt::skip]
const SQL_KW: &[&str] = &[
    "add", "all", "alter", "and", "any", "as", "asc", "autoincrement", "begin", "between",
    "bigint", "blob", "boolean", "by", "cascade", "case", "cast", "char", "check", "collate",
    "column", "commit", "conflict", "constraint", "create", "cross", "database", "date", "decimal",
    "default", "delete", "desc", "distinct", "do", "drop", "else", "end", "except", "exists",
    "explain", "false", "float", "for", "foreign", "from", "full", "glob", "group", "having", "if",
    "ignore", "in", "index", "inner", "insert", "int", "integer", "intersect", "into", "is",
    "join", "key", "left", "like", "limit", "natural", "not", "nothing", "null", "numeric",
    "offset", "on", "or", "order", "outer", "over", "partition", "pragma", "primary", "real",
    "recursive", "references", "replace", "returning", "right", "rollback", "row", "select",
    "serial", "set", "table", "temp", "temporary", "text", "then", "timestamp", "to",
    "transaction", "trigger", "true", "truncate", "union", "unique", "update", "using", "vacuum",
    "values", "varchar", "view", "when", "where", "window", "with", "without",
];

fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Rust => RUST_KW,
        Lang::TypeScript => TS_KW,
        Lang::Go => GO_KW,
        Lang::C => C_KW,
        Lang::Generic => GENERIC_KW,
        Lang::Python => PY_KW,
        Lang::Shell => SHELL_KW,
        Lang::Nix => NIX_KW,
        Lang::Sql => SQL_KW,
        _ => &[],
    }
}

fn is_kw(list: &[&str], word: &str, case_insensitive: bool) -> bool {
    if !case_insensitive {
        return list.binary_search(&word).is_ok();
    }
    let mut buf = [0u8; 24];
    if word.len() > buf.len() {
        return false;
    }
    for (d, s) in buf.iter_mut().zip(word.bytes()) {
        *d = s.to_ascii_lowercase();
    }
    let w = &buf[..word.len()];
    list.binary_search_by(|k| k.as_bytes().cmp(w)).is_ok()
}

#[cfg(test)]
mod tests;
