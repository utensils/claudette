//! What a document's frame may tell the shell.
//! The document's own scripts can post anything the bridge can, so every
//! message is untrusted: known kinds, the mounted document, size limits.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::doc_refs::{MAX_CHOICE_CAPTION_LENGTH, MAX_CHOICE_ID_LENGTH, MAX_CHOICE_NAME_LENGTH};

const MAX_QUOTE: usize = 2000;
const MESSAGES_PER_SECOND: usize = 60;
const LINKS_PER_SECOND: usize = 1;

/// A choice field as the composer pill will show it: `1..=max` UTF-16 units,
/// not blank and without control characters, its bidi controls removed. The
/// whole message is dropped otherwise: nothing is clipped here.
fn choice_text(value: &str, max: usize) -> Option<String> {
    if value.encode_utf16().count() > max {
        return None;
    }
    let bidi = |c: &char| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let text: String = value.chars().filter(|c| !bidi(c)).collect();
    (!text.trim().is_empty() && !text.chars().any(char::is_control)).then_some(text)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// The selected text; empty once cleared.
    Selection(String),
    /// A web link clicked just now. Ask before opening it.
    Link(String),
    /// Choose clicked in a choice block.
    Choice {
        id: String,
        name: String,
        caption: String,
    },
}

/// A sliding one-second window.
#[derive(Default)]
struct Limit(Vec<Instant>);

impl Limit {
    fn allow(&mut self, max: usize, now: Instant) -> bool {
        self.0
            .retain(|t| now.duration_since(*t) < Duration::from_secs(1));
        let ok = self.0.len() < max;
        if ok {
            self.0.push(now);
        }
        ok
    }
}

#[derive(Default)]
pub struct Gate {
    messages: Limit,
    links: Limit,
}

impl Gate {
    /// `raw` is the host page's envelope: the document's message in `data`,
    /// and whether the user acted in this frame just now.
    pub fn read(&mut self, raw: &str, doc: (&str, u32), now: Instant) -> Option<Note> {
        if !self.messages.allow(MESSAGES_PER_SECOND, now) {
            return None;
        }
        let raw: Value = serde_json::from_str(raw).ok()?;
        let data = raw["data"].as_object()?;
        let link = data.get("kind").and_then(Value::as_str) == Some("open-link");
        // Charged before any other check, so refused links count too.
        let link_allowed = link && self.links.allow(LINKS_PER_SECOND, now);
        let text = |key: &str| data.get(key).and_then(Value::as_str);
        if data.get("claudetteDoc") != Some(&Value::from(1))
            || text("documentId") != Some(doc.0)
            || data.get("version") != Some(&Value::from(doc.1))
        {
            return None;
        }
        let acted = raw["active"] == true && raw["focused"] == true;
        match text("kind")? {
            "selection" => text("quote")
                .filter(|q| q.encode_utf16().count() <= MAX_QUOTE)
                .map(|q| Note::Selection(q.to_owned())),
            "open-link" if acted && link_allowed => {
                crate::views::documents::links::openable(text("url")?).map(Note::Link)
            }
            "choice" if acted => Some(Note::Choice {
                id: choice_text(text("optionId")?, MAX_CHOICE_ID_LENGTH)?,
                name: choice_text(text("optionName")?, MAX_CHOICE_NAME_LENGTH)?,
                caption: choice_text(text("caption")?, MAX_CHOICE_CAPTION_LENGTH)?,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn send(gate: &mut Gate, active: bool, extra: Value, at: Instant) -> Option<Note> {
        let mut data = json!({"claudetteDoc": 1, "documentId": "d", "version": 2});
        for (k, v) in extra.as_object().unwrap() {
            data[k] = v.clone();
        }
        let raw = json!({"active": active, "focused": active, "data": data}).to_string();
        gate.read(&raw, ("d", 2), at)
    }

    #[test]
    fn only_the_mounted_documents_known_messages_count() {
        let (mut g, now) = (Gate::default(), Instant::now());
        let quote = json!({"kind": "selection", "quote": "hi"});
        assert_eq!(
            send(&mut g, false, quote, now),
            Some(Note::Selection("hi".into()))
        );
        for bad in [
            json!({"kind": "selection", "quote": "x".repeat(2001)}),
            json!({"kind": "selection", "quote": 3}),
            json!({"kind": "selection", "quote": "hi", "version": 3}),
            json!({"kind": "selection", "quote": "hi", "documentId": "other"}),
            json!({"kind": "selection", "quote": "hi", "claudetteDoc": 2}),
            json!({"kind": "run", "quote": "hi"}),
        ] {
            assert_eq!(send(&mut g, true, bad.clone(), now), None, "{bad}");
        }
        assert_eq!(g.read("[]", ("d", 2), now), None);
    }

    #[test]
    fn a_link_needs_a_fresh_gesture_and_a_web_address() {
        let link = |url: &str| json!({"kind": "open-link", "url": url});
        let now = Instant::now();
        let ok = "https://example.com/a";
        let mut g = Gate::default();
        assert_eq!(send(&mut g, false, link(ok), now), None);
        // The refused one used up this second.
        assert_eq!(send(&mut g, true, link(ok), now), None);
        let later = now + Duration::from_secs(2);
        assert_eq!(
            send(&mut g, true, link(ok), later),
            Some(Note::Link(ok.into()))
        );
        for (i, bad) in ["javascript:alert(1)", "file:///etc/passwd", "mailto:a@b.c"]
            .into_iter()
            .enumerate()
        {
            let at = later + Duration::from_secs(2 * (i as u64 + 1));
            assert_eq!(send(&mut g, true, link(bad), at), None, "{bad}");
        }
    }

    #[test]
    fn a_link_with_credentials_or_odd_characters_is_refused() {
        let start = Instant::now();
        let mut g = Gate::default();
        let long = format!("https://example.com/{}", "a".repeat(2048));
        for (i, bad) in [
            "https://bank.example@evil.example/",
            "https://user:pw@evil.example/",
            "https://example.com/a b",
            "https://example.com/\u{202e}gpj.exe",
            "https://exämple.com/",
            "https://example.com/%zz",
            long.as_str(),
        ]
        .into_iter()
        .enumerate()
        {
            let at = start + Duration::from_secs(2 * i as u64);
            let link = json!({"kind": "open-link", "url": bad});
            assert_eq!(send(&mut g, true, link, at), None, "{bad}");
        }
    }

    #[test]
    fn a_choice_cannot_disguise_itself_in_the_composer() {
        let (mut g, now) = (Gate::default(), Instant::now());
        let choice = |id: &str, name: &str| json!({"kind": "choice", "optionId": id, "optionName": name, "caption": "c"});
        assert_eq!(
            send(&mut g, true, choice("a", "Plan \u{202e}A"), now),
            Some(Note::Choice {
                id: "a".into(),
                name: "Plan A".into(),
                caption: "c".into(),
            })
        );
        let long = "x".repeat(201);
        for (id, name) in [
            ("a", "two\nlines"),
            ("a", " "),
            ("a", long.as_str()),
            ("seventeen letters", "A"),
        ] {
            assert_eq!(send(&mut g, true, choice(id, name), now), None, "{name:?}");
        }
    }

    #[test]
    fn a_flood_is_cut_off() {
        let (mut g, now) = (Gate::default(), Instant::now());
        let quote = || json!({"kind": "selection", "quote": "hi"});
        let passed = (0..200)
            .filter(|_| send(&mut g, true, quote(), now).is_some())
            .count();
        assert_eq!(passed, MESSAGES_PER_SECOND);
        assert!(send(&mut g, true, quote(), now + Duration::from_secs(1)).is_some());
    }
}
