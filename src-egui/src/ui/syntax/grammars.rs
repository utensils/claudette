//! The background worker reads enabled, manifest-declared grammar files.
//! All three renderers run on the UI thread and share its immutable snapshot.
mod lexer;
#[cfg(test)]
mod tests;

use super::{Kind, Lang, Mode, Tk};
use claudette::{grammar_provider, plugin_runtime::PluginRegistry};
use lexer::Lexer;
use std::{cell::RefCell, collections::HashMap, sync::Arc};

thread_local! {
    static ACTIVE: RefCell<Option<Arc<Catalog>>> = const { RefCell::new(None) };
}

#[derive(Debug, Default)]
pub struct Catalog {
    generation: u64,
    names: HashMap<String, Lang>,
    extensions: HashMap<String, Lang>,
    first_lines: Vec<(regex_automata::dfa::regex::Regex, Lang)>,
    lexers: Vec<Lexer>,
}

impl Catalog {
    pub fn load(registry: &PluginRegistry, generation: u64) -> Self {
        let mut index = grammar_provider::list_registry(registry);
        let mut out = Self {
            generation,
            ..Self::default()
        };
        index
            .grammars
            .sort_by(|a, b| a.plugin_name.cmp(&b.plugin_name));
        for info in index.grammars.into_iter().take(64) {
            let Some(lang) = index
                .languages
                .iter()
                .find(|l| l.plugin_name == info.plugin_name && l.id == info.language)
            else {
                continue;
            };
            let Ok(text) = grammar_provider::read_grammar(registry, &info.plugin_name, &info.path)
            else {
                continue;
            };
            let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            // Keep native scanners for built-ins (notably Nix interpolation).
            // A contribution can still extend their names and file mappings.
            let mut id = Lang::from_ext(&lang.id.to_ascii_lowercase());
            if matches!(id, Lang::Generic | Lang::Plain) {
                let Some(lexer) = Lexer::new(&json) else {
                    continue;
                };
                id = Lang::Plugin(out.lexers.len() as u8);
                out.lexers.push(lexer);
            }
            for name in std::iter::once(&lang.id)
                .chain(&lang.aliases)
                .chain(&lang.filenames)
            {
                if !name.is_empty() {
                    out.names.entry(name.to_ascii_lowercase()).or_insert(id);
                }
            }
            if let Some(first) = lang
                .first_line_pattern
                .as_deref()
                .filter(|s| !s.is_empty() && s.len() <= 2048)
                .and_then(|pattern| lexer::compile(&[pattern], 32 * 1024))
                && !first.is_match("")
            {
                out.first_lines.push((first, id));
            }
            for ext in &lang.extensions {
                let ext = ext.trim_start_matches('.');
                if !ext.is_empty() {
                    out.extensions.entry(ext.to_ascii_lowercase()).or_insert(id);
                }
            }
        }
        out
    }

    /// Recolor open files without losing edits, caret or undo history.
    pub fn apply(self: Arc<Self>, s: &mut crate::state::AppState) {
        let applied = ACTIVE.with_borrow_mut(|active| {
            if active
                .as_ref()
                .is_some_and(|old| old.generation > self.generation)
            {
                return false;
            }
            *active = Some(self);
            true
        });
        if !applied {
            return;
        }
        for doc in s.docs.values_mut() {
            let lang = Lang::for_document(&doc.path, doc.buf.line(0));
            if lang != doc.lang || matches!(lang, Lang::Plugin(_)) {
                doc.lang = lang;
                doc.hl = None;
                doc.layout = None;
                doc.pages = None;
            }
        }
    }
}

impl Lang {
    /// Match a shebang only if the path has no known language. Limit
    /// the prefix on minified files.
    pub fn for_document(path: &str, first: &str) -> Self {
        let lang = Self::from_path(path);
        if lang != Self::Plain || first.is_empty() {
            return lang;
        }
        let first = &first[..first.floor_char_boundary(1024)];
        ACTIVE
            .with_borrow(|active| {
                active
                    .as_ref()?
                    .first_lines
                    .iter()
                    .find(|(pattern, _)| pattern.is_match(first))
                    .map(|(_, lang)| *lang)
            })
            .unwrap_or(lang)
    }
}

pub(super) fn lookup(name: &str) -> Option<Lang> {
    ACTIVE.with_borrow(|active| {
        let set = active.as_ref()?;
        if let Some(id) = set.names.get(name) {
            return Some(*id);
        }
        let mut suffix = name;
        while let Some((_, tail)) = suffix.split_once('.') {
            if let Some(id) = set.extensions.get(tail) {
                return Some(*id);
            }
            suffix = tail;
        }
        set.extensions.get(name).copied()
    })
}

pub(super) fn scan(index: u8, tk: &mut Tk<'_>) {
    ACTIVE.with_borrow(|active| {
        if let Some(lexer) = active.as_ref().and_then(|s| s.lexers.get(index as usize)) {
            lexer.scan(tk);
        }
    });
}
