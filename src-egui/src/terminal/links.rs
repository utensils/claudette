//! Clickable URLs: OSC 8 hyperlinks and
//! plain `http(s)` text. A plain click opens; only those two schemes do.

use super::engine::{RenderGrid, ScreenPos, TerminalEngine, attr};

/// A link under the pointer and its cells `(viewport row, start, end)`.
#[derive(Debug, PartialEq)]
pub(super) struct Link {
    pub url: String,
    pub cells: Vec<(usize, u16, u16)>,
    /// OSC 8: the visible text need not be the address.
    pub explicit: bool,
}

fn web(url: &str) -> bool {
    let scheme = |p: &str| {
        url.get(..p.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(p))
    };
    scheme("http://") || scheme("https://")
}

/// The link at viewport cell `(row, col)`.
pub(super) fn at(
    engine: &dyn TerminalEngine,
    grid: &RenderGrid,
    row: usize,
    col: u16,
) -> Option<Link> {
    let offset = engine.scroll_state().offset as u32;
    let screen = |row: usize, col: u16| ScreenPos {
        row: offset + row as u32,
        col,
    };
    if row >= grid.rows.len() || col >= grid.cols {
        return None;
    }
    if let Some(url) = engine.hyperlink_at(screen(row, col)) {
        if !web(&url) {
            return None;
        }
        let same = |c: u16| engine.hyperlink_at(screen(row, c)).as_ref() == Some(&url);
        let start = (0..col)
            .rev()
            .take_while(|&c| same(c))
            .last()
            .unwrap_or(col);
        let end = (col + 1..grid.cols)
            .take_while(|&c| same(c))
            .last()
            .unwrap_or(col);
        return Some(Link {
            url,
            cells: vec![(row, start, end + 1)],
            explicit: true,
        });
    }
    // The whole soft-wrapped line. One cut off by the viewport would open a
    // truncated address, so it is not a link until scrolled into view.
    let mut first = row;
    while engine.row_continues(screen(first, 0).row) {
        first = first.checked_sub(1)?;
    }
    let mut last = row;
    while engine.row_continues(screen(last, 0).row + 1) {
        last += 1;
        if last >= grid.rows.len() {
            return None;
        }
    }
    let mut chars = Vec::new();
    let mut places = Vec::new();
    for (y, r) in grid.rows.iter().enumerate().take(last + 1).skip(first) {
        for (x, cell) in r.cells.iter().enumerate() {
            if cell.flags & attr::SPACER != 0 {
                continue;
            }
            let width = if cell.flags & attr::WIDE != 0 { 2 } else { 1 };
            let text = r.cell_text(cell);
            for ch in if text.is_empty() { " " } else { text }.chars() {
                chars.push(ch);
                places.push((y, x as u16, x as u16 + width));
            }
        }
    }
    let hit = places
        .iter()
        .position(|&(y, s, e)| y == row && (s..e).contains(&col))?;
    let (start, end) = find_urls(&chars)
        .into_iter()
        .find(|&(s, e)| (s..e).contains(&hit))?;
    let mut cells: Vec<(usize, u16, u16)> = Vec::new();
    for &(y, s, e) in &places[start..end] {
        match cells.last_mut() {
            Some(run) if run.0 == y => run.2 = e,
            _ => cells.push((y, s, e)),
        }
    }
    Some(Link {
        url: chars[start..end].iter().collect(),
        cells,
        explicit: false,
    })
}

/// Char ranges of the plain URLs in `text`: `(https?|HTTPS?)://`, then
/// anything but blanks and a few delimiters, not ending in punctuation.
fn find_urls(text: &[char]) -> Vec<(usize, usize)> {
    let body = |c: char| !c.is_whitespace() && !"\"'!*(){}|\\^<>`".contains(c);
    let ends = |c: char| body(c) && !":,.?~[]".contains(c);
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let scheme = ["http://", "https://", "HTTP://", "HTTPS://"]
            .iter()
            .find(|p| text.len() - i >= p.len() && p.chars().zip(&text[i..]).all(|(a, &b)| a == b));
        let Some(scheme) = scheme else {
            i += 1;
            continue;
        };
        let from = i + scheme.len();
        let mut end = from + text[from..].iter().take_while(|&&c| body(c)).count();
        while end > from && !ends(text[end - 1]) {
            end -= 1;
        }
        if end > from {
            out.push((i, end));
        }
        i = end.max(from);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::engine::{GhosttyEngine, GridSize};
    use super::*;

    fn found(s: &str) -> Vec<String> {
        let chars: Vec<char> = s.chars().collect();
        find_urls(&chars)
            .into_iter()
            .map(|(a, b)| chars[a..b].iter().collect())
            .collect()
    }

    #[test]
    fn plain_urls_stop_at_delimiters_and_punctuation() {
        assert_eq!(
            found("see (https://a.dev/x?q=1), then http://b.io."),
            ["https://a.dev/x?q=1", "http://b.io"]
        );
        assert_eq!(found("\"HTTPS://C.D/e\""), ["HTTPS://C.D/e"]);
        assert!(found("ftp://a.b file:///etc http:// https://.").is_empty());
    }

    fn screen(text: &str) -> (GhosttyEngine, RenderGrid) {
        let mut e = GhosttyEngine::new(GridSize {
            cols: 20,
            rows: 5,
            cell_w_px: 8,
            cell_h_px: 16,
        })
        .unwrap();
        e.feed(text.as_bytes());
        let mut grid = RenderGrid::default();
        e.refresh(&mut grid);
        (e, grid)
    }

    #[test]
    fn wrapped_urls_are_one_link() {
        let (e, g) = screen("go https://example.com/a/long/path ok");
        let link = at(&e, &g, 1, 2).unwrap();
        assert_eq!(link.url, "https://example.com/a/long/path");
        assert_eq!(link.cells, [(0, 3, 20), (1, 0, 14)]);
        assert!(!link.explicit);
        assert!(at(&e, &g, 0, 1).is_none(), "the text before is not");
    }

    #[test]
    fn osc8_links_open_only_web_addresses() {
        let (e, g) = screen(
            "\x1b]8;;https://example.com/\x1b\\docs\x1b]8;;\x1b\\ \
             \x1b]8;;file:///etc/passwd\x1b\\no\x1b]8;;\x1b\\",
        );
        let link = at(&e, &g, 0, 2).unwrap();
        assert_eq!(link.url, "https://example.com/");
        assert_eq!(link.cells, [(0, 0, 4)]);
        assert!(link.explicit);
        assert!(at(&e, &g, 0, 5).is_none());
    }
}
