//! Shared hit testing for selectable transcript prose and Markdown previews.
use super::inline::{self, Line};
use super::is_safe_markdown_url;
use crate::file_links::{self, Origin, Target};
use crate::theme::fonts::{Weight, mono};
use crate::ui::blocks::BlockHost;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Rect, Stroke, Ui};
use std::ops::Range;

pub(super) enum Destination {
    Browser(String),
    Editor(Target),
    External(file_links::ExternalFile),
}

/// How a path in the text is marked as a link (`.cc-file-path-link`).
pub(super) struct Look {
    pub color: Color32,
    pub line: Color32,
    pub mono: bool,
    /// Inline code: a bare word may name a file.
    pub whole: bool,
}

pub(super) type Links = Vec<(Range<usize>, Destination)>;

pub(super) fn destination(host: Option<&BlockHost>, url: &str) -> Option<Destination> {
    if is_safe_markdown_url(url) {
        return Some(Destination::Browser(url.trim().to_string()));
    }
    let host = host?;
    if let Some(target) = file_links::resolve(host, url, Origin::Markdown) {
        return Some(Destination::Editor(target));
    }
    let path = percent_encoding::percent_decode_str(url.strip_prefix("claudettepath:")?)
        .decode_utf8()
        .ok()?;
    file_links::ExternalFile::from_chat(host, &path).map(Destination::External)
}

/// What tells a path from a word.
fn in_path(b: u8) -> bool {
    matches!(b, b'.' | b'/' | b'\\' | b'@')
}

/// The next run of text without white space from `at` on that could be a path,
/// or any run at all (`whole`). Prose is looked through in every frame, and
/// few of its words qualify.
fn next_chunk(src: &str, at: usize, whole: bool) -> Option<Range<usize>> {
    let rest = &src[at..];
    let hit = if whole {
        rest.find(|c: char| !c.is_whitespace())?
    } else {
        rest.bytes().position(in_path)?
    };
    let start = rest[..hit]
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = rest[hit..]
        .find(char::is_whitespace)
        .map_or(rest.len(), |i| hit + i);
    Some(at + start..at + end)
}

/// Resolve only the names visible in this paragraph, ignoring ambiguous
/// basenames. Keep punctuation, original spelling and spacing intact.
pub(super) fn append(
    job: &mut LayoutJob,
    links: &mut Links,
    host: Option<&BlockHost>,
    src: &str,
    format: TextFormat,
    look: &Look,
) {
    let Some(host) = host.filter(|h| h.worktree.is_some()) else {
        job.append(src, 0., format);
        return;
    };
    let mut rest = src;
    let mut at = 0;
    while let Some(chunk) = next_chunk(src, at, look.whole) {
        at = chunk.end;
        let trimmed = src[chunk.clone()].trim_start_matches(['(', '[', '{', '"', '\'', '<']);
        let token =
            trimmed.trim_end_matches(['.', ',', ':', ';', ')', ']', '}', '"', '\'', '>', '!', '?']);
        let start = chunk.end - trimmed.len();
        if token.is_empty() || !token.bytes().any(in_path) && !look.whole {
            continue;
        }
        if let Some(target) = file_links::resolve(host, token, Origin::Prose)
            .map(Destination::Editor)
            .or_else(|| file_links::ExternalFile::from_chat(host, token).map(Destination::External))
        {
            let last = src.len() - rest.len();
            if start > last {
                job.append(&src[last..start], 0., format.clone())
            }
            let mut f = format.clone();
            f.color = look.color;
            f.underline = Stroke::new(1., look.line);
            if look.mono {
                f.font_id = mono(f.font_id.size, Weight::Regular);
            }
            let a = job.text.len();
            job.append(token, 0., f);
            links.push((a..job.text.len(), target));
            rest = &src[start + token.len()..];
        }
    }
    if !rest.is_empty() {
        job.append(rest, 0., format);
    }
}

fn hit(g: &egui::Galley, pos: egui::Vec2) -> Option<usize> {
    // cursor_from_pos rounds to the nearest insertion point. A link's
    // rightmost half glyph should still open it, and blank space at the
    // end of a wrapped row must never open the next line's link.
    let mut start = 0;
    for row in &g.rows {
        if row.rect().contains(pos.to_pos2()) {
            let x = pos.x - row.pos.x;
            let column = row
                .glyphs
                .partition_point(|glyph| glyph.pos.x <= x)
                .checked_sub(1)?;
            return g
                .text()
                .char_indices()
                .nth(start + column)
                .map(|(idx, _)| idx);
        }
        start += row.char_count_including_newline().0;
    }
    None
}

pub(super) fn show(ui: &mut Ui, line: Line, host: Option<&BlockHost>) -> Rect {
    let Line {
        mut job,
        links,
        boxes,
    } = line;
    job.wrap.max_width = job.wrap.max_width.min(ui.available_width());
    let active = crate::ui::text_search::mark(&mut job);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let back = (!boxes.is_empty()).then(|| ui.painter().add(egui::Shape::Noop));
    let resp = ui.add(egui::Label::new(galley.clone()).selectable(true));
    let rect = Rect::from_center_size(resp.rect.center(), galley.size());
    let origin = rect.min - galley.rect.min.to_vec2();
    if let Some(back) = back {
        ui.painter()
            .set(back, inline::boxes(&boxes, &galley, origin));
    }
    crate::ui::text_search::locate(active, &galley, resp.rect.top());
    if links.is_empty() || !ui.is_enabled() {
        return rect;
    }
    let Some(at) = resp.hover_pos().and_then(|p| hit(&galley, p - origin)) else {
        return rect;
    };
    let Some((_, link)) = links.into_iter().find(|(range, _)| range.contains(&at)) else {
        return rect;
    };
    let clicked = resp.clicked() && !ui.input(|i| i.modifiers.shift);
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    if clicked {
        link.open(ui, host);
    } else {
        resp.on_hover_text(match link {
            Destination::Browser(url) => url,
            Destination::External(file) => file.path().display().to_string(),
            Destination::Editor(target) => target.path,
        });
    }
    rect
}

impl Destination {
    pub fn open(self, ui: &Ui, host: Option<&BlockHost>) {
        use crate::ui::blocks::{BlockIntent, push_intent};
        match self {
            Self::Browser(url) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
            Self::External(file) => push_intent(ui, BlockIntent::ExternalFile(file)),
            Self::Editor(target) => {
                if let Some(host) = host {
                    target.open(ui, host, false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const LOOK: Look = Look {
        color: Color32::WHITE,
        line: Color32::WHITE,
        mono: false,
        whole: false,
    };

    #[test]
    #[cfg(unix)]
    fn external_prose_and_encoded_paths_keep_workspace_links_first() {
        let host = BlockHost {
            workspace_id: Some("ws".into()),
            worktree: Some("/tmp/ws".into()),
            files: Some(Arc::new(file_links::Index::new(vec!["src/lib.rs".into()]))),
            ..Default::default()
        };
        let mut job = LayoutJob::default();
        let mut links = vec![];
        let text = "/tmp/ws/src/lib.rs and (/tmp/data.csv:2). https://example.org/no";
        append(
            &mut job,
            &mut links,
            Some(&host),
            text,
            TextFormat::default(),
            &Look {
                whole: true,
                ..LOOK
            },
        );
        assert_eq!(text, job.text);
        assert_eq!(links.len(), 2);
        assert!(matches!(&links[0].1, Destination::Editor(_)));
        assert!(matches!(&links[1].1, Destination::External(_)));
        assert_eq!(&text[links[1].0.clone()], "/tmp/data.csv:2");
        assert!(
            matches!(destination(Some(&host),"claudettepath:/tmp/report%201.csv"),Some(Destination::External(p)) if p.path().ends_with("report 1.csv"))
        );
        for forged in [
            "claudettepath:https%3A%2F%2Fexample.net/example.csv",
            "claudettepath:/tmp/a%00b.md",
            "claudettepath:/tmp/%2e%2e/b.csv",
            "claudettepath:/tmp/ws/missing.txt",
        ] {
            assert!(destination(Some(&host), forged).is_none(), "{forged}");
        }
    }

    #[test]
    fn chunks_are_the_words_that_could_be_paths() {
        let text = "\u{a0}one a.rs  \u{2003}(b/c)\nend. é\u{3000}ü@x  ";
        let chunks = |whole| {
            let mut out = vec![];
            let mut at = 0;
            while let Some(chunk) = next_chunk(text, at, whole) {
                at = chunk.end;
                out.push(&text[chunk]);
            }
            out
        };
        let words: Vec<_> = text.split_whitespace().collect();
        assert_eq!(chunks(true), words);
        assert_eq!(chunks(false), ["a.rs", "(b/c)", "end.", "ü@x"]);
    }

    #[test]
    fn prose_uses_byte_ranges_without_losing_unicode_quotes_or_spacing() {
        let mut job = LayoutJob::default();
        let mut links = vec![];
        let h = BlockHost {
            workspace_id: Some("w".into()),
            worktree: Some("/test".into()),
            files: Some(Arc::new(file_links::Index::new(vec![
                "main.rs".into(),
                "src/é.rs".into(),
            ]))),
            ..Default::default()
        };
        let text = "🦀  [main.rs], run  (@é.rs:3:4-4:9). Unknown foo.rs";
        append(
            &mut job,
            &mut links,
            Some(&h),
            text,
            TextFormat::default(),
            &LOOK,
        );
        assert_eq!(job.text, text);
        assert_eq!(links.len(), 2);
        assert_eq!(&text[links[0].0.clone()], "main.rs");
        assert_eq!(&text[links[1].0.clone()], "@é.rs:3:4-4:9");
        assert!(matches!(
            destination(Some(&h), "https://example.com"),
            Some(Destination::Browser(_))
        ));
        assert!(matches!(
            destination(Some(&h), "./main.rs"),
            Some(Destination::Editor(_))
        ));
        for blocked in [
            "../main.rs",
            "file:///test/main.rs",
            "javascript:alert(1)",
            "/tmp/private.rs",
        ] {
            assert!(destination(Some(&h), blocked).is_none());
        }
    }
}
