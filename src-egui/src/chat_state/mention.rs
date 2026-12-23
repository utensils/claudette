//! The `@` picker's query and ranking.
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use claudette::model::DocumentSearchHit;

use crate::file_links::Index;

const MAX_RESULTS: usize = 50;
/// Documents offered under the files.
const MAX_DOCUMENTS: usize = 5;
pub const ADD_DIR: &str = "add-dir";

/// A file or folder (its path ends in `/`) and the part that matched.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub path: String,
    pub hit: Range<usize>,
}

impl Match {
    pub fn is_dir(&self) -> bool {
        self.path.ends_with('/')
    }
}

#[derive(Debug, Clone, Default)]
pub struct Picker {
    pub query: Option<String>,
    pub selected: usize,
    pub dismissed: bool,
    pub files: Vec<Match>,
    /// The listing `files` came from.
    listing: Option<Arc<Index>>,
    pub documents: Vec<DocumentSearchHit>,
    /// When the current query was typed, until its document search is sent.
    pub typed: Option<Instant>,
}

impl Picker {
    /// Follow the draft. Returns whether the query is new.
    pub fn follow(&mut self, query: &str, listing: Option<&Arc<Index>>) -> bool {
        let new = self.query.as_deref() != Some(query);
        if new {
            self.query = Some(query.to_owned());
            self.selected = 0;
            self.dismissed = false;
            self.typed = Some(Instant::now());
            // The last answer stays until the next, minus what no longer fits.
            self.documents.retain(|d| titled(&d.document.title, query));
        }
        let same = match (&self.listing, listing) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if new || !same {
            self.listing = listing.cloned();
            self.files = listing.map(|l| rank(l, query)).unwrap_or_default();
        }
        new
    }

    /// Documents found for `query`; an answer for an older one is dropped.
    pub fn found(&mut self, query: &str, hits: Vec<DocumentSearchHit>) {
        if self.query.as_deref() == Some(query) {
            let fits = hits
                .into_iter()
                .filter(|d| titled(&d.document.title, query));
            self.documents = fits.take(MAX_DOCUMENTS).collect();
        }
    }
}

/// The library search also matches bodies; a mention goes by title.
fn titled(title: &str, query: &str) -> bool {
    title.to_lowercase().contains(&query.to_lowercase())
}

/// The `@` token the caret is in: its byte range (with the `@`) and query.
pub fn query(text: &str, caret: usize) -> Option<(Range<usize>, &str)> {
    let caret = text.char_indices().nth(caret).map_or(text.len(), |c| c.0);
    let before = &text[..caret];
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    let opens = before[..at].chars().next_back();
    (opens.is_none_or(char::is_whitespace) && !query.contains(char::is_whitespace))
        .then_some((at..caret, query))
}

pub fn offers_add_dir(query: &str) -> bool {
    !query.is_empty() && ADD_DIR.contains(&query.to_lowercase())
}

/// Every folder above the listed files, then the files, best match first.
pub fn rank(files: &[String], query: &str) -> Vec<Match> {
    let mut dirs = std::collections::BTreeSet::new();
    for file in files {
        for (i, _) in file.match_indices('/') {
            dirs.insert(&file[..=i]);
        }
    }
    let paths = dirs.into_iter().chain(files.iter().map(String::as_str));
    if query.is_empty() {
        let all = paths.take(MAX_RESULTS).map(|p| Match {
            path: p.to_owned(),
            hit: 0..0,
        });
        return all.collect();
    }
    let query = query.to_lowercase();
    let mut scored: Vec<(f32, &str, Range<usize>)> = paths
        .filter_map(|p| score(p, &query).map(|(score, hit)| (score, p, hit)))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let best = scored.into_iter().take(MAX_RESULTS);
    best.map(|(_, path, hit)| Match {
        path: path.to_owned(),
        hit,
    })
    .collect()
}

fn score(path: &str, query: &str) -> Option<(f32, Range<usize>)> {
    // Ranges are byte offsets into `path`: lowercase only what keeps them.
    let lower = path.to_ascii_lowercase();
    let name = lower.rfind('/').map_or(0, |i| i + 1);
    let len = |s: &str| s.len() as f32;
    let boost = if path.ends_with('/') { 0.5 } else { 0. };
    if let Some(at) = lower[name..].find(query) {
        let start = name + at;
        let score = 100. + len(query) / len(&lower[name..]) * 50.;
        return Some((score + boost, start..start + query.len()));
    }
    if let Some(at) = lower.find(query) {
        let score = 50. + len(query) / len(&lower) * 25.;
        return Some((score + boost, at..at + query.len()));
    }
    if let Some((score, at)) = subsequence(&path[name..], query) {
        return Some((20. + score + boost, name + at..name + at));
    }
    subsequence(path, query).map(|(score, at)| (5. + score + boost, at..at))
}

/// `scoreSubsequence`: denser, contiguous matches at word starts win.
fn subsequence(target: &str, query: &str) -> Option<(f32, usize)> {
    let mut wanted = query.chars().peekable();
    let mut hits: Vec<usize> = Vec::new();
    for (i, c) in target.char_indices() {
        if wanted.peek().is_some_and(|w| *w == c.to_ascii_lowercase()) {
            hits.push(i);
            wanted.next();
        }
    }
    if wanted.peek().is_some() {
        return None;
    }
    let (first, last) = (*hits.first()?, *hits.last()?);
    let n = hits.len() as f32;
    let bytes = target.as_bytes();
    let boundary = |i: usize| {
        i == 0
            || matches!(bytes[i - 1], b'/' | b'-' | b'_' | b'.' | b' ')
            || (bytes[i - 1].is_ascii_lowercase() && bytes[i].is_ascii_uppercase())
    };
    let starts = hits.iter().filter(|i| boundary(**i)).count() as f32;
    let pairs = hits.windows(2).filter(|w| w[1] == w[0] + 1).count() as f32;
    let contiguous = if n > 1. { pairs / (n - 1.) } else { 1. };
    let score = n / (last + 1 - first) as f32 * 10.
        + contiguous * 8.
        + starts / n * 6.
        + (1. - first as f32 / target.len() as f32) * 3.;
    Some((score, first))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_opens_after_whitespace_and_closes_at_the_next() {
        assert_eq!(query("@", 1), Some((0..1, "")));
        assert_eq!(query("é @src/ma x", 9), Some((3..10, "src/ma")));
        assert_eq!(query("mail@host", 9), None);
        assert_eq!(query("@a b", 4), None);
        assert!(offers_add_dir("Dir") && !offers_add_dir("") && !offers_add_dir("dirs"));
    }

    #[test]
    fn names_beat_paths_and_paths_beat_scattered_letters() {
        let files: Vec<String> = ["main/lib.rs", "src/main.rs", "src/my_ai_note.rs"]
            .map(String::from)
            .into();
        let paths = |q: &str| {
            rank(&files, q)
                .into_iter()
                .map(|m| m.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths("main"),
            ["src/main.rs", "main/", "main/lib.rs", "src/my_ai_note.rs"],
            "a folder ranks as a path"
        );
        assert_eq!(paths("mn")[0], "src/my_ai_note.rs", "word starts win");
        assert_eq!(paths("")[..2], ["main/", "src/"]);
        assert!(paths("zz").is_empty());
        assert_eq!(rank(&files, "MAIN")[0].hit, 4..8);
    }
}
