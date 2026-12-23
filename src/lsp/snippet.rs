//! Snippet text (`fn ${1:name}($2) {\n\t$0\n}`) as plain text and the places
//! the cursor visits. Variables become their default. Never fails: text that
//! is no snippet stays as it is.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snippet {
    pub text: String,
    /// In visiting order: character ranges of `text` that are edited
    /// together. The last one is where the cursor ends up.
    pub stops: Vec<Vec<(usize, usize)>>,
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    out: String,
    /// Characters in `out`.
    len: usize,
    stops: BTreeMap<u32, Vec<(usize, usize)>>,
    /// What each number was first given as its text.
    values: BTreeMap<u32, String>,
    depth: usize,
}

impl Parser<'_> {
    fn push(&mut self, c: char) {
        self.out.push(c);
        self.len += 1;
    }

    fn number(&mut self) -> Option<u32> {
        let mut digits = String::new();
        while let Some(d) = self.chars.next_if(char::is_ascii_digit) {
            digits.push(d);
        }
        digits.parse().ok()
    }

    fn name(&mut self) -> bool {
        let mut any = false;
        while self
            .chars
            .next_if(|c| c.is_ascii_alphanumeric() || *c == '_')
            .is_some()
        {
            any = true;
        }
        any
    }

    fn stop(&mut self, n: u32, from: usize) {
        self.stops.entry(n).or_default().push((from, self.len));
    }

    /// Text up to the `}` that closes the placeholder, or to the end.
    fn text(&mut self, nested: bool) {
        while let Some(c) = self.chars.next() {
            match c {
                '\\' => match self.chars.next_if(|c| matches!(c, '$' | '}' | '\\')) {
                    Some(c) => self.push(c),
                    None => self.push('\\'),
                },
                '}' if nested => return,
                '$' if self.depth < 16 => self.dollar(),
                c => self.push(c),
            }
        }
    }

    fn dollar(&mut self) {
        let from = self.len;
        if let Some(n) = self.number() {
            // The copy of an earlier placeholder shows its text.
            for c in self.values.get(&n).cloned().unwrap_or_default().chars() {
                self.push(c);
            }
            return self.stop(n, from);
        }
        if self.chars.next_if_eq(&'{').is_none() {
            if !self.name() {
                self.push('$');
            }
            return;
        }
        let n = self.number();
        if n.is_none() && !self.name() {
            self.push('$');
            self.push('{');
            return;
        }
        match self.chars.next() {
            Some(':') => {
                self.depth += 1;
                self.text(true);
                self.depth -= 1;
            }
            Some('|') => self.choice(),
            Some('/') => self.skip_transform(),
            Some('}') => {
                let value = n.and_then(|n| self.values.get(&n)).cloned();
                for c in value.unwrap_or_default().chars() {
                    self.push(c);
                }
            }
            _ => {}
        }
        if let Some(n) = n {
            let value: String = self.out.chars().skip(from).collect();
            self.values.entry(n).or_insert(value);
            self.stop(n, from);
        }
    }

    /// `|one,two|}`: the first one.
    fn choice(&mut self) {
        let mut first = true;
        while let Some(c) = self.chars.next() {
            match c {
                '\\' => {
                    if let Some(c) = self.chars.next().filter(|_| first) {
                        self.push(c);
                    }
                }
                ',' => first = false,
                '|' if self.chars.next_if_eq(&'}').is_some() => return,
                c if first => self.push(c),
                _ => {}
            }
        }
    }

    /// `/regex/format/options}` is not carried out.
    fn skip_transform(&mut self) {
        let mut depth = 1;
        while let Some(c) = self.chars.next() {
            match c {
                '\\' => {
                    self.chars.next();
                }
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return;
            }
        }
    }
}

impl Snippet {
    pub fn parse(text: &str) -> Self {
        let mut p = Parser {
            chars: text.chars().peekable(),
            out: String::new(),
            len: 0,
            stops: BTreeMap::new(),
            values: BTreeMap::new(),
            depth: 0,
        };
        p.text(false);
        let last = p.stops.remove(&0);
        let mut stops: Vec<_> = p.stops.into_values().collect();
        stops.push(last.unwrap_or_else(|| vec![(p.len, p.len)]));
        Self { text: p.out, stops }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> (String, Vec<Vec<(usize, usize)>>) {
        let s = Snippet::parse(s);
        (s.text, s.stops)
    }

    #[test]
    fn stops_come_in_order_and_the_last_one_is_zero() {
        assert_eq!(
            parse("for ${2:é} in ${1:iter} {\n\t$0\n}"),
            (
                "for é in iter {\n\t\n}".into(),
                vec![vec![(9, 13)], vec![(4, 5)], vec![(17, 17)]]
            )
        );
        assert_eq!(parse("a()"), ("a()".into(), vec![vec![(3, 3)]]));
    }

    #[test]
    fn copies_nesting_choices_and_variables_have_text() {
        assert_eq!(
            parse("${1:a}=$1;${1}"),
            (
                "a=a;a".into(),
                vec![vec![(0, 1), (2, 3), (4, 5)], vec![(5, 5)]]
            )
        );
        assert_eq!(
            parse("f(${1:x, ${2:y}})"),
            (
                "f(x, y)".into(),
                vec![vec![(2, 6)], vec![(5, 6)], vec![(7, 7)]]
            )
        );
        assert_eq!(parse("${1|one,two|}!").0, "one!");
        assert_eq!(
            parse("${TM_FILENAME:main}$NOPE${1/(.*)/${1:/upcase}/}").0,
            "main"
        );
    }

    #[test]
    fn broken_or_escaped_text_stays_readable() {
        assert_eq!(parse(r"\$1 \} \n cost: $ {").0, r"$1 } \n cost: $ {");
        assert_eq!(parse("${1:open").0, "open");
        assert_eq!(parse("${").0, "${");
        assert_eq!(parse(&"${1:".repeat(100_000)).1.len(), 2);
    }
}
