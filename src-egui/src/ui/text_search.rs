//! Temporary row-local transcript search. Split existing text sections
//! at hit boundaries so links, syntax, selection and glyph positions survive.
//! Inactive outside a transcript row, including in the editor and documents.
use crate::theme::ThemeTokens;
use egui::{
    Color32, Galley,
    text::{CCursor, LayoutJob},
};
use std::{cell::RefCell, ops::Range, sync::Arc};

#[derive(Default, Debug, Clone, Copy)]
pub struct Hits {
    pub count: usize,
    pub active_y: Option<f32>,
    pub expanded: bool,
}

/// One-to-one case folding preserves source positions (e.g. Turkish İ).
fn fold(c: char) -> char {
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(a), None) => a,
        _ => c,
    }
}

#[derive(Debug)]
pub struct Needle {
    lower: String,
    count: usize,
}

impl Needle {
    pub fn new(s: &str) -> Self {
        Self {
            lower: s.chars().map(fold).collect(),
            count: s.chars().count(),
        }
    }
    /// Match a literal across formatting boundaries. No matches overlap.
    fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        if self.count == 0 || text.len() < self.count {
            return vec![];
        }
        if text.is_ascii() {
            if !self.lower.is_ascii() {
                return vec![];
            }
            return text
                .to_ascii_lowercase()
                .match_indices(&self.lower)
                .map(|(i, s)| i..i + s.len())
                .collect();
        }
        let mut folded = String::with_capacity(text.len());
        let mut changed = false;
        for c in text.chars() {
            let f = fold(c);
            changed |= c.len_utf8() != f.len_utf8();
            folded.push(f);
        }
        let mut hits: Vec<_> = folded
            .match_indices(&self.lower)
            .map(|(i, s)| i..i + s.len())
            .collect();
        if changed && !hits.is_empty() {
            let mut original = text
                .char_indices()
                .zip(folded.char_indices())
                .map(|((a, _), (b, _))| (a, b))
                .chain(std::iter::once((text.len(), folded.len())))
                .peekable();
            for hit in &mut hits {
                for edge in [&mut hit.start, &mut hit.end] {
                    while original.peek().is_some_and(|&(_, b)| b < *edge) {
                        original.next();
                    }
                    if let Some(&(a, _)) = original.peek() {
                        *edge = a;
                    }
                }
            }
        }
        hits
    }
    pub fn contains(&self, text: &str) -> bool {
        if self.count == 0 || text.len() < self.count {
            return false;
        }
        if text.is_ascii() {
            text.to_ascii_lowercase().contains(&self.lower)
        } else {
            text.chars()
                .map(fold)
                .collect::<String>()
                .contains(&self.lower)
        }
    }
}

struct Row {
    query: Arc<Needle>,
    active: Option<usize>,
    hit: Color32,
    current: Color32,
    foreground: Color32,
    hits: Hits,
}

thread_local! {
    static ROW:RefCell<Option<Row>>=const{RefCell::new(None)};
}

pub fn with_row<R>(
    query: &Arc<Needle>,
    active: Option<usize>,
    t: &ThemeTokens,
    draw: impl FnOnce() -> R,
) -> (R, Hits) {
    let row = Row {
        query: Arc::clone(query),
        active,
        hit: t.c.accent_bg_strong,
        current: t.c.accent_primary,
        foreground: t.c.on_accent,
        hits: Hits::default(),
    };
    let previous = ROW.replace(Some(row));
    let out = draw();
    let row = ROW.replace(previous).expect("search row");
    (out, row.hits)
}

/// Temporarily reveal a folded block. The user's expansion preference
/// is never written by search.
pub fn reveal(text: &str) -> bool {
    ROW.with_borrow_mut(|row| {
        let Some(row) = row else { return false };
        let yes = row.query.contains(text);
        row.hits.expanded |= yes;
        yes
    })
}

pub fn active() -> bool {
    ROW.with_borrow(Option::is_some)
}

/// The result is a character offset, while LayoutSection uses byte offsets.
pub fn mark(job: &mut LayoutJob) -> Option<usize> {
    ROW.with_borrow_mut(|row| {
        let row = row.as_mut()?;
        let ranges = row.query.ranges(&job.text);
        if ranges.is_empty() {
            return None;
        }
        let current = row.active.and_then(|a| a.checked_sub(row.hits.count));
        row.hits.count += ranges.len();
        let caret = current
            .and_then(|i| ranges.get(i))
            .map(|r| job.text[..r.start].chars().count());
        let mut index = 0;
        let mut sections = Vec::with_capacity(job.sections.len() + 2 * ranges.len());
        for section in job.sections.drain(..) {
            let start = section.byte_range.start.0;
            let end = section.byte_range.end.0;
            let mut pos = start;
            while pos < end {
                while ranges.get(index).is_some_and(|hit| hit.end <= pos) {
                    index += 1;
                }
                let mut part = section.clone();
                let mut stop = end;
                if let Some(hit) = ranges.get(index) {
                    if hit.start <= pos {
                        stop = end.min(hit.end);
                        if current == Some(index) {
                            part.format.background = row.current;
                            part.format.color = row.foreground;
                        } else {
                            part.format.background = row.hit;
                        }
                    } else {
                        stop = end.min(hit.start);
                    }
                }
                if pos != start {
                    part.leading_space = 0.;
                }
                part.byte_range = pos.into()..stop.into();
                sections.push(part);
                pos = stop;
            }
        }
        job.sections = sections;
        caret
    })
}

pub fn locate(at: Option<usize>, galley: &Galley, top: f32) {
    if let Some(at) = at {
        let y = top + galley.pos_from_cursor(CCursor::new(at)).center().y;
        ROW.with_borrow_mut(|row| {
            if let Some(row) = row {
                row.hits.active_y = Some(y);
            }
        });
    }
}

pub fn truncated(
    ui: &egui::Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
    y: f32,
) -> Arc<Galley> {
    if !active() {
        return super::primitives::truncated(ui, text, font, color, width);
    }
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: width.max(1.),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let at = mark(&mut job);
    let g = ui.fonts_mut(|f| f.layout_job(job));
    locate(at, &g, y - g.size().y * 0.5);
    g
}

pub fn plain(ui: &mut egui::Ui, text: &str, font: egui::FontId, color: Color32, line_height: f32) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    job.append(
        text,
        0.,
        egui::text::TextFormat {
            font_id: font,
            color,
            line_height: Some(line_height),
            ..Default::default()
        },
    );
    let at = mark(&mut job);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let rect = ui
        .add(egui::Label::new(galley.clone()).selectable(true))
        .rect;
    locate(at, &galley, rect.top());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_hits_are_nonoverlapping_and_use_original_utf8_bytes() {
        assert_eq!(Needle::new("aa").ranges("aAAAa"), [0..2, 2..4]);
        let literal = Needle::new("[+]").ranges("a[+]");
        assert_eq!(literal.len(), 1);
        assert_eq!(literal[0], 1..4);
        let text = "İKα💎α";
        let ranges = Needle::new("Α").ranges(text);
        assert_eq!(ranges, [5..7, 11..13]);
        assert_eq!(&text[ranges[1].clone()], "α");
        assert!(Needle::new("").ranges("text").is_empty());
    }
    #[test]
    fn a_hit_across_styles_counts_once_and_keeps_style_boundaries() {
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let mut job = LayoutJob::default();
        job.append("ê on", 0., Default::default());
        job.append(
            "e! one",
            0.,
            egui::text::TextFormat {
                italics: true,
                ..Default::default()
            },
        );
        let (caret, hits) = with_row(&Arc::new(Needle::new("ONE")), Some(0), &t, || {
            mark(&mut job)
        });
        assert_eq!(caret, Some(2));
        assert_eq!(hits.count, 2);
        assert_eq!(job.text, "ê one! one");
        assert_eq!(job.sections[1].format.background, t.c.accent_primary);
        assert_eq!(job.sections[2].format.background, t.c.accent_primary);
        assert!(job.sections[2].format.italics);
        assert_eq!(
            job.sections.last().unwrap().format.background,
            t.c.accent_bg_strong
        );
        assert!(!active());
    }
}
