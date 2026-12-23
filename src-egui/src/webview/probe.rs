//! The isolation probes' side of the web view (`src/tests/fixtures/documents`),
//! driven through the debug server. Debug builds and the `debug-server`
//! feature only.
//!
//! A probe's HTML stands in for one stored version on its way to the frame, so
//! it is shown by the real pane under the real policy. What the frame posts is
//! kept as it came, after the real gate has judged it.

use std::collections::HashMap;
use std::sync::Mutex;

use claudette::documents::protocol::DocumentHtmlSource;
use serde_json::{Value, json};

use super::Note;

const KEPT: usize = 200;

#[derive(Default)]
struct Probes {
    html: HashMap<(String, u32), String>,
    messages: Vec<Value>,
    blocked: Vec<String>,
}

static PROBES: Mutex<Option<Probes>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Probes) -> T) -> T {
    let mut probes = PROBES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(probes.get_or_insert_default())
}

/// Serve `html` for this version from now on, and forget what earlier probes did.
pub fn put(id: &str, version: u32, html: String) {
    with(|p| {
        p.messages.clear();
        p.blocked.clear();
        p.html.insert((id.to_owned(), version), html);
    });
}

fn cut(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

/// One message from the frame and what the gate made of it.
pub fn message(raw: &str, note: Option<&Note>) {
    let note = note.map(|n| format!("{n:?}"));
    with(|p| {
        if p.messages.len() < KEPT {
            p.messages
                .push(json!({"raw": cut(raw, 20_000), "note": note}));
        }
    });
}

pub fn blocked(url: &str) {
    with(|p| {
        if p.blocked.len() < KEPT {
            p.blocked.push(cut(url, 300).to_owned());
        }
    });
}

pub fn report() -> Value {
    with(|p| json!({"messages": p.messages, "blocked_navigations": p.blocked}))
}

/// The store, with probes standing in.
pub struct Over<'a>(pub &'a dyn DocumentHtmlSource);

impl DocumentHtmlSource for Over<'_> {
    fn html(&self, id: &str, version: u32) -> Option<String> {
        with(|p| p.html.get(&(id.to_owned(), version)).cloned())
            .or_else(|| self.0.html(id, version))
    }

    fn resources(&self, id: &str, version: u32) -> Option<String> {
        if with(|p| p.html.contains_key(&(id.to_owned(), version))) {
            return None;
        }
        self.0.resources(id, version)
    }

    fn cdn_allowlist(&self) -> Vec<String> {
        self.0.cdn_allowlist()
    }
}
