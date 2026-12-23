//! Read the inline workflow's display metadata without evaluating its script.
use std::sync::Arc;
#[derive(Default)]
struct Parser;
impl egui::cache::ComputerMut<&str, Arc<Meta>> for Parser {
    fn compute(&mut self, raw: &str) -> Arc<Meta> {
        Arc::new(Meta::read(raw))
    }
}

#[derive(Default)]
pub(super) struct Meta {
    pub title: String,
    pub description: Option<String>,
    pub script: Option<String>,
    pub resumed: bool,
}

fn property(literal: &str, key: &str) -> Option<String> {
    let start = literal
        .match_indices(key)
        .find(|(index, _)| {
            !literal[..*index].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                && literal[*index + key.len()..].trim_start().starts_with(':')
        })?
        .0;
    let value = literal[start + key.len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    let q = value.chars().next()?;
    if !matches!(q, '\'' | '"' | '`') {
        return None;
    }
    let v = value[1..].split_once(q)?.0.trim();
    (!v.is_empty() && !v.contains("${")).then(|| v.to_owned())
}

fn meta(script: &str) -> Option<&str> {
    let mut rest = script;
    let literal = loop {
        let (_, after) = rest.split_once("export")?;
        if let Some(body) = after
            .trim_start()
            .strip_prefix("const")
            .and_then(|s| s.trim_start().strip_prefix("meta"))
            .and_then(|s| s.trim_start().strip_prefix('='))
            .map(str::trim_start)
            .filter(|s| s.starts_with('{'))
        {
            break body;
        }
        rest = after;
    };
    let mut depth = 0;
    let mut quote = None;
    let mut chars = literal.char_indices().take(4000);
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' {
                chars.next();
            } else if c == q {
                quote = None;
            }
        } else {
            match c {
                '\'' | '"' | '`' => quote = Some(c),
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&literal[..=i]);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn from_path(path: &str) -> Option<String> {
    let file = path.rsplit(['\\', '/']).next()?;
    let stem = [".js", ".mjs", ".cjs"]
        .iter()
        .find_map(|ext| file.strip_suffix(ext))
        .unwrap_or(file);
    let name = stem
        .rsplit_once("-wf_")
        .filter(|(_, suffix)| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .map_or(stem, |(prefix, _)| prefix)
        .trim();
    (!name.is_empty()).then(|| name.to_owned())
}

impl Meta {
    // A large script can be referenced from both a visible card and its
    // composer pill. Parse it once, and release it when it leaves the frame.
    pub fn cached(ctx: &egui::Context, raw: &str) -> Arc<Self> {
        ctx.memory_mut(|m| {
            m.caches
                .cache::<egui::cache::FrameCache<Arc<Meta>, Parser>>()
                .get(raw)
                .clone()
        })
    }

    pub fn read(input: &str) -> Self {
        let mut json = serde_json::from_str::<serde_json::Value>(input).unwrap_or_default();
        let get = |key: &str| {
            json.get(key)?
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let script = get("script");
        let literal = script.and_then(meta);
        let title = get("name")
            .map(str::to_owned)
            .or_else(|| literal.and_then(|s| property(s, "name")))
            .or_else(|| get("scriptPath").and_then(from_path))
            .or_else(|| get("description").map(str::to_owned))
            .unwrap_or_else(|| "Workflow".to_string());
        let description = literal.and_then(|s| property(s, "description"));
        let resumed = get("resumeFromRunId").is_some();
        let script = if script.is_some()
            && let Some(serde_json::Value::String(text)) = json.get_mut("script")
        {
            Some(std::mem::take(text))
        } else {
            None
        };
        Self {
            title,
            description,
            resumed,
            script,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Meta;
    #[test]
    fn stable_workflow_title_ignores_names_outside_the_literal() {
        let m = Meta::read(
            r#"{"script":"export const meta = {name: 'Check {notes}',description: 'Read pages'}; agent({name: 'Other'})","resumeFromRunId":"old"}"#,
        );
        assert_eq!(m.title, "Check {notes}");
        assert_eq!(m.description.as_deref(), Some("Read pages"));
        assert!(m.resumed);
        assert_eq!(
            Meta::read(r#"{"scriptPath":"D:\\work\\quick-wf_123-a.mjs"}"#).title,
            "quick"
        );
        assert_eq!(
            Meta::read(r#"{"name":"Override","script":"export const meta={name:'Sample'}"}"#).title,
            "Override"
        );
        assert_eq!(
            Meta::read(r#"{"script":"export const meta = {name:'unfinished'"}"#).title,
            "Workflow"
        );
    }
}
