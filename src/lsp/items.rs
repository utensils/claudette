//! A completion list, prepared so that narrowing it costs little: that is done
//! on the UI thread for every key.

use super::text::Pos;
use super::types::Item;

/// So many characters of all items together are compared with what is typed,
/// and of one item at most `LONGEST`: a list of 10,000 is narrowed in less than
/// a millisecond whatever is in it.
const MOST: usize = 512 * 1024;
const LONGEST: usize = 256;
/// Nothing that is longer than this is completed.
const MOST_TYPED: usize = 4096;

#[derive(Debug, Default, PartialEq)]
pub struct Items {
    list: Vec<Item>,
    /// What the typed text is compared with, in lower case: the first `limit`
    /// characters.
    folded: Vec<String>,
    limit: usize,
    /// The most characters an item has.
    longest: usize,
    /// The order the server wants.
    order: Vec<u32>,
}

/// Character by character, so that a part folds like the whole.
fn fold(text: &str) -> impl Iterator<Item = char> {
    text.chars().flat_map(char::to_lowercase)
}

/// The end of the line before the caret, in lower case. What is typed of an
/// item is the end of this, wherever it starts: folding it once is enough.
struct Typed {
    folded: String,
    /// Where each character starts in `folded`, and its end.
    at: Vec<usize>,
}

impl Typed {
    fn new(before: &str, most: usize) -> Self {
        let from = before.char_indices().rev().take(most).last();
        let end = from.map_or("", |(at, _)| &before[at..]);
        let mut all = Self {
            folded: String::new(),
            at: vec![0],
        };
        for c in end.chars() {
            all.folded.extend(c.to_lowercase());
            all.at.push(all.folded.len());
        }
        all
    }

    /// The last `n` characters. `None`: no item is as long as that.
    fn last(&self, n: usize) -> Option<&str> {
        let i = (self.at.len() - 1).checked_sub(n)?;
        Some(&self.folded[self.at[i]..])
    }
}

/// The first `n` characters.
fn start_of(text: &str, n: usize) -> &str {
    if text.len() <= n {
        return text;
    }
    let end = text.char_indices().nth(n);
    end.map_or(text, |(at, _)| &text[..at])
}

/// Lower is better. The case matters less than the server's own order.
/// `long`: more than one character is typed.
fn rank(folded: &str, typed: &str, long: bool) -> Option<usize> {
    if folded.starts_with(typed) {
        return Some(0);
    }
    let in_order = if typed.is_ascii() {
        let (mut rest, mut want) = (folded.bytes(), typed.bytes());
        rest.next() == want.next() && want.all(|c| rest.any(|r| r == c))
    } else {
        let (mut rest, mut want) = (folded.chars(), typed.chars());
        rest.next() == want.next() && want.all(|c| rest.any(|r| r == c))
    };
    if in_order {
        return Some(1);
    }
    (long && folded.contains(typed)).then_some(2)
}

impl std::ops::Deref for Items {
    type Target = [Item];

    /// The items as the server sent them.
    fn deref(&self) -> &[Item] {
        &self.list
    }
}

impl Items {
    /// Not for the UI thread: it sorts and copies.
    pub fn new(list: Vec<Item>) -> Self {
        let mut order: Vec<u32> = (0..list.len() as u32).collect();
        let key = |i: u32| (&list[i as usize].sort, &list[i as usize].label, i);
        order.sort_unstable_by(|a, b| key(*a).cmp(&key(*b)));
        let limit = (MOST / list.len().max(1)).clamp(1, LONGEST);
        let folded = list.iter().map(|i| fold(&i.filter).take(limit).collect());
        let folded: Vec<String> = folded.collect();
        let longest = list.iter().map(|i| i.filter.chars().count()).max();
        Self {
            limit,
            longest: longest.unwrap_or(0).min(MOST_TYPED),
            folded,
            order,
            list,
        }
    }

    /// The items that fit `before`, the text before the caret at `caret`, best
    /// first. `start`: where the word starts that they complete.
    pub fn fit(&self, caret: Pos, start: usize, before: &str) -> Vec<u32> {
        let all = Typed::new(before, self.longest);
        let mut found: [Vec<u32>; 3] = Default::default();
        for &i in &self.order {
            let span = self.list[i as usize].span;
            let span = span.filter(|s| s.0.line == caret.line && s.0.col <= caret.col);
            let n = caret.col.saturating_sub(span.map_or(start, |s| s.0.col));
            let rank = match n {
                0 => Some(0),
                _ => all
                    .last(n)
                    .map(|typed| start_of(typed, self.limit))
                    .and_then(|typed| rank(&self.folded[i as usize], typed, n > 1)),
            };
            if let Some(rank) = rank {
                found[rank].push(i);
            }
        }
        found.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(filter: &str, sort: &str) -> Item {
        Item {
            label: filter.into(),
            filter: filter.into(),
            sort: sort.into(),
            ..Item::default()
        }
    }

    fn fit(items: &Items, before: &str, start: usize) -> Vec<String> {
        let caret = Pos {
            line: 0,
            col: before.chars().count(),
        };
        let found = items.fit(caret, start, before).into_iter();
        let label = |i: u32| items[i as usize].label.clone();
        found.map(label).collect()
    }

    #[test]
    fn the_best_come_first_and_equal_ones_as_the_server_wants() {
        let all = [
            ("push", "2"),
            ("pop", "1"),
            ("Path", "3"),
            ("a_push", "0"),
            ("élan", "9"),
        ];
        let items = Items::new(all.iter().map(|i| item(i.0, i.1)).collect());
        assert_eq!(fit(&items, "🦀.", 2).len(), 5);
        assert_eq!(fit(&items, "🦀.p", 2), ["pop", "push", "Path"]);
        assert_eq!(fit(&items, "🦀.pu", 2), ["push", "a_push"]);
        assert_eq!(fit(&items, "🦀.ph", 2), ["push", "Path"]);
        assert_eq!(fit(&items, "🦀.pH", 2), ["push", "Path"]);
        assert_eq!(fit(&items, "🦀.É", 2), ["élan"]);
        assert_eq!(fit(&items, "🦀.x", 2), Vec::<String>::new());
    }

    /// Every item can replace text from another place.
    #[test]
    fn an_item_fits_wherever_its_text_starts() {
        let line = "a.b.c.d.e.f.g.h.i.j.value";
        let end = line.len();
        let one = |from: usize, filter: &str| Item {
            span: Some((Pos { line: 0, col: from }, Pos { line: 0, col: end })),
            ..item(filter, "")
        };
        // The whole line, and the end of it after each dot.
        let mut all: Vec<Item> = (0..10).map(|i| one(i * 2, &line[i * 2..])).collect();
        all.push(one(20, "value_of"));
        all.push(one(20, "other"));
        let found = fit(&Items::new(all), line, 20);
        assert_eq!(found.len(), 11, "{found:?}");
        assert!(found.contains(&"value_of".into()) && !found.contains(&"other".into()));
    }

    /// The start is enough to tell when more is typed than is compared.
    #[test]
    fn a_very_long_item_fits_what_is_typed_of_it() {
        let name = "é".repeat(LONGEST) + "_and_more";
        let items = Items::new(vec![item(&name, "")]);
        for n in [LONGEST - 1, LONGEST, LONGEST + 5] {
            let typed: String = name.chars().take(n).collect();
            assert_eq!(fit(&items, &typed, 0), [name.as_str()], "{n}");
        }
        assert!(fit(&items, &"é".repeat(LONGEST - 1).replacen("é", "x", 1), 0).is_empty());
    }

    /// Run with `--release --nocapture` for the numbers.
    #[test]
    fn a_long_line_and_many_items_stay_cheap() {
        let line = format!("{}va", "é ".repeat(200_000));
        let end = line.chars().count();
        let place = |col: usize| {
            let at = |col| Pos { line: 0, col };
            Some((at(col), at(end)))
        };
        let real = |typed: &str| -> (Items, String, usize) {
            let items = (0..10_000).map(|i| Item {
                span: place(end - 2),
                ..item(&format!("some_value_of_kind_{i}"), &format!("{i:05}"))
            });
            let start = end - typed.len();
            (Items::new(items.collect()), line.clone(), start)
        };
        let long = "v".repeat(LONGEST);
        let hostile = (0..10_000).map(|i| Item {
            span: place(end - 1 - i % 300),
            ..item(&long, &format!("{i:05}"))
        });
        let hostile = (Items::new(hostile.collect()), line.clone(), end - 2);
        let mut took = Vec::new();
        for (items, line, start) in [real("va"), hostile] {
            let began = std::time::Instant::now();
            let runs = 20;
            for _ in 0..runs {
                let caret = Pos { line: 0, col: end };
                std::hint::black_box(items.fit(caret, start, &line));
            }
            took.push(began.elapsed() / runs);
        }
        println!("10,000 items: {:?}, the worst ones: {:?}", took[0], took[1]);
        // Unoptimised, and with room for a busy machine. Walking the line for
        // each item takes minutes.
        assert!(took.iter().sum::<std::time::Duration>().as_secs() < 5);
    }
}
