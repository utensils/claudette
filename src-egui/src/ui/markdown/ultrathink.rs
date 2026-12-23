//! `renderUltrathinkText` in a sent message: the word's letters in the
//! rainbow, at rest (the composer's shimmers).

use egui::text::{ByteIndex, LayoutJob};
use std::ops::Range;

use crate::chat_state::input::ultrathink;
use crate::views::chat::composer::decor::rainbow;

/// Recolour every `ultrathink` outside `skip` (file links keep their colour).
pub(super) fn paint(job: &mut LayoutJob, skip: &[Range<usize>]) {
    let letters: Vec<(usize, usize)> = ultrathink(&job.text)
        .filter(|w| !skip.iter().any(|s| s.start < w.end && w.start < s.end))
        .flat_map(|w| w.enumerate())
        .map(|(i, at)| (at, i))
        .collect();
    if letters.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(job.sections.len() + letters.len() * 2);
    for section in job.sections.drain(..) {
        let (mut at, end) = (section.byte_range.start.0, section.byte_range.end.0);
        let mut space = section.leading_space;
        let mut push = |range: Range<usize>, color| {
            let mut format = section.format.clone();
            if let Some(color) = color {
                format.color = color;
            }
            let mut piece = section.clone();
            piece.leading_space = std::mem::take(&mut space);
            piece.byte_range = ByteIndex(range.start)..ByteIndex(range.end);
            piece.format = format;
            out.push(piece);
        };
        let from = letters.partition_point(|&(b, _)| b < at);
        for &(b, i) in letters[from..].iter().take_while(|&&(b, _)| b < end) {
            if b > at {
                push(at..b, None);
            }
            push(b..b + 1, Some(rainbow(i, 0.0)));
            at = b + 1;
        }
        if at < end {
            push(at..end, None);
        }
    }
    job.sections = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_letter_takes_its_colour_and_links_are_left_alone() {
        let text = "é Ultrathink a/ultrathink";
        let mut job = LayoutJob::default();
        job.append(text, 0.0, Default::default());
        let link = text.find("a/").unwrap()..text.len();
        paint(&mut job, std::slice::from_ref(&link));
        let color_at = |b: usize| {
            job.sections
                .iter()
                .find(|s| s.byte_range.start.0 <= b && b < s.byte_range.end.0)
                .map(|s| s.format.color)
        };
        assert_eq!(color_at(3), Some(rainbow(0, 0.0)));
        assert_eq!(color_at(9), Some(rainbow(6, 0.0)));
        assert_eq!(color_at(10), Some(rainbow(0, 0.0)));
        let plain = egui::TextFormat::default().color;
        assert_eq!(color_at(link.start + 2), Some(plain));
        let covered: usize = job
            .sections
            .iter()
            .map(|s| s.byte_range.end.0 - s.byte_range.start.0)
            .sum();
        assert_eq!(covered, text.len());
    }
}
