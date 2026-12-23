//! TextMate match, begin/end and local repository rules for languages
//! without a built-in scanner. Compile bounded automata off the paint thread.
//! Skip unsupported Oniguruma constructs instead of evaluating plugin code.
use super::{Kind, Mode, Tk};
use regex_automata::{
    Input,
    dfa::{dense, regex::Regex},
    nfa::thompson,
    util::syntax,
};
use serde_json::Value;

const MAX_RULES: usize = 96;
const MAX_PATTERN: usize = 2048;

#[derive(Debug)]
struct Rule {
    kind: Kind,
    end: Option<Regex>,
}

#[derive(Debug)]
pub(super) struct Lexer {
    starts: Regex,
    rules: Vec<Rule>,
}

fn syntax_config() -> syntax::Config {
    syntax::Config::new().unicode(false).utf8(false)
}

pub(super) fn compile(patterns: &[&str], limit: usize) -> Option<Regex> {
    Regex::builder()
        .syntax(syntax_config())
        .thompson(thompson::Config::new().nfa_size_limit(Some(limit)))
        .dense(
            dense::Config::new()
                .dfa_size_limit(Some(limit))
                .determinize_size_limit(Some(limit)),
        )
        .build_many(patterns)
        .ok()
}

fn category(scope: &str) -> Option<Kind> {
    Some(match scope.split('.').next()? {
        "comment" => Kind::Comment,
        "string" => Kind::String,
        "keyword" if scope.contains(".operator") => Kind::Operator,
        "keyword" | "storage" => Kind::Keyword,
        "constant" if scope.contains(".numeric") => Kind::Number,
        "constant" if scope.contains(".escape") => Kind::Escape,
        "constant" => Kind::Keyword,
        "support" | "entity" if scope.contains(".function") => Kind::Function,
        "entity" if scope.contains(".tag") => Kind::Tag,
        "entity" if scope.contains(".attribute-name") => Kind::Attribute,
        "support" | "entity" => Kind::Type,
        "variable" => Kind::Variable,
        "punctuation" => Kind::Delimiter,
        _ => return None,
    })
}

/// Follow reachable rules in declaration order, visiting each repository
/// entry once. TextMate grammars commonly include themselves.
fn collect<'a>(
    root: &'a Value,
    value: &'a Value,
    rules: &mut Vec<(&'a str, Rule)>,
    seen: &mut std::collections::HashSet<&'a str>,
    depth: u8,
) {
    if depth >= 24 || rules.len() >= MAX_RULES {
        return;
    }
    if let Some(id) = value["include"].as_str().and_then(|s| s.strip_prefix('#')) {
        if seen.insert(id)
            && let Some(group) = root["repository"].get(id)
        {
            collect(root, group, rules, seen, depth + 1);
        }
        return;
    }
    let start = value["match"].as_str().or_else(|| value["begin"].as_str());
    if let Some(start) = start
        && let Some(kind) = value["name"]
            .as_str()
            .or_else(|| value["contentName"].as_str())
            .and_then(category)
    {
        if start.is_empty()
            || start.len() > MAX_PATTERN
            || syntax::parse_with(start, &syntax_config()).is_err()
        {
            return;
        }
        let end = if value.get("begin").is_some() {
            let Some(end) = value["end"]
                .as_str()
                .filter(|s| s.len() <= MAX_PATTERN)
                .and_then(|end| compile(&[end], 32 * 1024))
            else {
                return;
            };
            Some(end)
        } else {
            None
        };
        rules.push((start, Rule { kind, end }));
    } else if let Some(nested) = value["patterns"].as_array() {
        for rule in nested {
            collect(root, rule, rules, seen, depth + 1);
        }
    }
}

impl Lexer {
    pub(super) fn new(root: &Value) -> Option<Self> {
        let mut rules = Vec::new();
        collect(root, root, &mut rules, &mut Default::default(), 0);
        if rules.is_empty() {
            return None;
        }
        let (patterns, rules): (Vec<_>, Vec<_>) = rules.into_iter().unzip();
        Some(Self {
            starts: compile(&patterns, 1024 * 1024)?,
            rules,
        })
    }

    pub(super) fn scan(&self, tk: &mut Tk<'_>) {
        // Limit paint work on minified files and degenerate grammars.
        if tk.n() > 64 * 1024 {
            tk.st.reset_mode();
            return;
        }
        for _ in 0..2048 {
            if tk.st.mode == Mode::Plugin {
                let Some(rule) = self.rules.get(tk.st.aux as usize) else {
                    tk.st.reset_mode();
                    return;
                };
                let Some(end) = &rule.end else {
                    tk.st.reset_mode();
                    return;
                };
                let mut pos = tk.pos;
                loop {
                    let Some(m) = end.find(Input::new(tk.s).span(pos..tk.n())) else {
                        tk.emit(tk.n(), rule.kind);
                        return;
                    };
                    if rule.kind == Kind::String
                        && m.len() == 1
                        && tk.b[..m.start()]
                            .iter()
                            .rev()
                            .take_while(|&&c| c == b'\\')
                            .count()
                            % 2
                            == 1
                    {
                        pos = m.end();
                        continue;
                    }
                    tk.emit(m.end(), rule.kind);
                    tk.st.reset_mode();
                    break;
                }
            }
            if tk.pos >= tk.n() {
                return;
            }
            let Some(m) = self.starts.find(Input::new(tk.s).span(tk.pos..tk.n())) else {
                return;
            };
            if m.is_empty() || !tk.s.is_char_boundary(m.start()) || !tk.s.is_char_boundary(m.end())
            {
                tk.emit(m.start() + 1, Kind::Plain);
                continue;
            }
            let index = m.pattern().as_usize();
            let rule = &self.rules[index];
            tk.emit(m.start(), Kind::Plain);
            tk.emit(m.end(), rule.kind);
            if rule.end.is_some() {
                tk.st.set(Mode::Plugin, index as u8, 0);
            }
        }
    }
}
