//! Provider ordering. Keep the two newest version
//! bands per family together, including variants of the same version.
use super::{Caps, PickerModel};
use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind, AgentBackendModel};
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
struct Version {
    family: String,
    parts: Vec<u64>,
    suffix: String,
}

/// A version can be in the id or display label, e.g. gpt-6.2-sol or
/// Gemini 3.5. Treat unversioned names as opaque and keep their order.
fn version(m: &AgentBackendModel) -> Option<Version> {
    let text = format!("{} {}", m.id, m.label).to_ascii_lowercase();
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if !b.is_ascii_lowercase()
            || (i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            continue;
        }
        let mut end = i + 1;
        while bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
            end += 1
        }
        let mut p = end;
        if bytes
            .get(p)
            .is_some_and(|b| *b == b'-' || b.is_ascii_whitespace())
            && bytes.get(p + 1).is_some_and(u8::is_ascii_digit)
        {
            p += 1;
        } else {
            while bytes[end - 1].is_ascii_digit() {
                end -= 1
            }
            if end == p {
                continue;
            }
            p = end;
        }
        let mut parts = Vec::new();
        loop {
            let start = p;
            while bytes.get(p).is_some_and(u8::is_ascii_digit) {
                p += 1;
            }
            parts.push(text[start..p].parse().ok()?);
            if !matches!(bytes.get(p), Some(b'.' | b'-'))
                || !bytes.get(p + 1).is_some_and(u8::is_ascii_digit)
            {
                break;
            }
            p += 1;
        }
        let suffix = text[p..]
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .next()
            .unwrap_or_default();
        return Some(Version {
            family: text[i..end].to_owned(),
            parts,
            suffix: suffix.to_owned(),
        });
    }
    None
}

pub(super) fn append(out: &mut Vec<PickerModel>, b: &AgentBackendConfig, group: &str) {
    let custom = b.kind == AgentBackendKind::OpenAiApi;
    let manual = b.discovered_models.is_empty() || custom;
    let hidden: HashSet<_> = b.hidden_models.iter().map(String::as_str).collect();
    let mut narrowed = false;
    let mut families = HashMap::new();
    let mut ranked = Vec::new();
    for m in b
        .discovered_models
        .iter()
        .chain(b.manual_models.iter().filter(|_| manual))
    {
        if m.id.is_empty() {
            continue;
        }
        if hidden.contains(m.id.as_str()) && b.default_model.as_deref() != Some(&m.id) {
            narrowed = true;
            continue;
        }
        let v = version(m);
        let family = v.as_ref().map_or(usize::MAX, |v| {
            let n = families.len();
            *families.entry(v.family.clone()).or_insert(n)
        });
        ranked.push((family, v, m));
    }
    ranked.sort_by(|(a, l, _), (b, r, _)| {
        a.cmp(b).then_with(|| match (l, r) {
            (Some(x), Some(y)) => y.parts.cmp(&x.parts).then_with(|| x.suffix.cmp(&y.suffix)),
            _ => std::cmp::Ordering::Equal,
        })
    });
    let mut seen = HashSet::new();
    let mut previous = None;
    let mut band = 0;
    let native_codex = b.kind == AgentBackendKind::CodexNative;
    for (family, parsed, m) in &ranked {
        let legacy = parsed.as_ref().is_some_and(|v| {
            if let Some((last, parts)) = previous {
                if last != family {
                    band = 0
                } else if parts != &v.parts {
                    band += 1
                }
            }
            previous = Some((family, &v.parts));
            band >= 2
                && !narrowed
                && !(custom && b.manual_models.iter().any(|entry| entry.id == m.id))
        });
        if !seen.insert(&m.id) {
            continue;
        }
        out.push(PickerModel {
            id: m.id.clone(),
            label: if m.label.is_empty() {
                m.id.clone()
            } else {
                m.label.clone()
            },
            group: group.to_owned(),
            backend_id: Some(b.id.clone()),
            legacy,
            caps: Caps {
                thinking: native_codex || b.capabilities.thinking,
                effort: native_codex || b.capabilities.effort,
                fast: native_codex || b.capabilities.fast_mode,
            },
            context_tokens: if m.context_window_tokens > 0 {
                m.context_window_tokens
            } else {
                b.context_window_default
            },
        });
    }
}

/// `distinctBackendLabels`: repeated names get " (2)", " (3)"…
pub fn distinct_labels(backends: &[AgentBackendConfig]) -> HashMap<String, String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = HashMap::new();
    for b in backends {
        let label = if b.kind == AgentBackendKind::CodexNative {
            "Codex".to_string()
        } else {
            b.label.clone()
        };
        if b.kind == AgentBackendKind::CodexSubscription {
            out.insert(b.id.clone(), label);
            continue;
        }
        let n = seen.entry(label.clone()).or_insert(0);
        *n += 1;
        let shown = if *n == 1 {
            label
        } else {
            format!("{label} ({n})")
        };
        out.insert(b.id.clone(), shown);
    }
    out
}
