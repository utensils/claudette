//! JavaScript and TypeScript: a lexer that knows nested templates, regular
//! expressions and JSX (the highlighter reads a line at a time and does
//! not), and indentation by brackets, tags and statements.
use super::sheet::{Base, Sheet, blank};
use crate::editor::indent::Indent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Names, keywords, decorators, and a `!` after a value.
    Word,
    /// Strings, templates, regular expressions, numbers and JSX text.
    Text,
    Comment,
    Op,
    Dot,
    Comma,
    Semi,
    Open(u8),
    Close(u8),
    /// `<name`.
    Tag,
    /// The `>` with children after it.
    TagEnd,
    /// `/>`.
    TagShut,
    /// `</name>`.
    Shut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    pub fn text<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start..self.end]
    }
}

enum Nest {
    /// A bracket, and whether it holds the condition of an `if` or a loop.
    Bracket(u8, usize, bool),
    Tag(usize, usize),
    Child(usize, usize),
}

fn name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'\\') || c >= 0x80
}

/// The end of a quoted string that opens at `i`, if it closes.
fn string(b: &[u8], i: usize) -> Option<usize> {
    let quote = b[i];
    let mut i = i + 1;
    while i < b.len() {
        match b[i] {
            b'\\' if b[i + 1..].starts_with(b"\r\n") => i += 3,
            b'\\' => i += 2,
            b'\n' => return None,
            c if c == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// The end of a template whose text starts at `i`, with all it nests.
fn template(b: &[u8], mut i: usize, depth: usize) -> Option<usize> {
    if depth > 64 {
        return None;
    }
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'`' => return Some(i + 1),
            b'$' if b.get(i + 1) == Some(&b'{') => {
                i += 2;
                let mut open = 1;
                // The last byte that is not space.
                let mut last = b'{';
                while open > 0 {
                    let c = *b.get(i)?;
                    i = match c {
                        b'`' => template(b, i + 1, depth + 1)?,
                        b'"' | b'\'' => string(b, i).unwrap_or(i + 1),
                        b'/' if b.get(i + 1) == Some(&b'*') => after(b, i + 2, b"*/")?,
                        b'/' if b.get(i + 1) == Some(&b'/') => line_end(b, i),
                        b'/' if b"(,=:[!&|?{};+->".contains(&last) => regex(b, i).unwrap_or(i + 1),
                        _ => i + 1,
                    };
                    if !c.is_ascii_whitespace() {
                        last = c;
                    }
                    open += (c == b'{') as usize;
                    open -= (c == b'}') as usize;
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn after(b: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    let rest = b.get(from..)?;
    let at = rest.windows(what.len()).position(|w| w == what)?;
    Some(from + at + what.len())
}

fn line_end(b: &[u8], from: usize) -> usize {
    let n = b[from..].iter().position(|c| *c == b'\n');
    n.map_or(b.len(), |n| from + n)
}

/// The end of a regular expression that opens at `i`, if it is one.
fn regex(b: &[u8], i: usize) -> Option<usize> {
    let mut class = false;
    let mut i = i + 1;
    while i < b.len() {
        match b[i] {
            b'\n' => return None,
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => {
                let flags = b[i + 1..].iter().take_while(|c| c.is_ascii_alphabetic());
                return Some(i + 1 + flags.count());
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// A value follows these words, so a slash after one opens an expression.
fn before_value(word: &str) -> bool {
    matches!(
        word,
        "return"
            | "typeof"
            | "case"
            | "in"
            | "of"
            | "delete"
            | "void"
            | "throw"
            | "new"
            | "else"
            | "do"
            | "instanceof"
            | "await"
            | "yield"
            | "default"
            | "extends"
    )
}

/// The end of the element name when a tag opens at `i`.
fn tag(text: &str, i: usize) -> Option<usize> {
    let b = text.as_bytes();
    let first = *b.get(i + 1)?;
    if first == b'>' {
        return Some(i + 1);
    }
    if !(first.is_ascii_alphabetic() || matches!(first, b'_' | b'$')) {
        return None;
    }
    let part = |c: &&u8| name_char(**c) || matches!(**c, b'.' | b':' | b'-');
    let end = i + 1 + b[i + 1..].iter().take_while(part).count();
    let rest = text[end..].trim_start();
    let word = rest.strip_prefix("extends");
    // `<T,>` and `<T extends X>` open the parameters of an arrow function.
    if rest.starts_with(',') || word.is_some_and(|r| r.starts_with(char::is_whitespace)) {
        return None;
    }
    let shut = || format!("</{}", &text[i + 1..end]);
    if rest.starts_with(">(") && !rest.contains(&shut()) {
        return None;
    }
    if b.get(end) != Some(&b'<') {
        return Some(end);
    }
    // `<List<string> …`: type arguments belong to the name.
    let mut depth = 0;
    for (n, c) in b[end..].iter().enumerate() {
        depth += (*c == b'<') as usize;
        depth -= (*c == b'>') as usize;
        if depth == 0 {
            return Some(end + n + 1);
        }
    }
    None
}

/// Every token, and where the text stops making sense: an unclosed quote, or
/// a bracket or tag without its other half.
pub fn lex(text: &str, jsx: bool) -> (Vec<Token>, Option<usize>) {
    let b = text.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut nest: Vec<Nest> = Vec::new();
    // Whether a value may come next: decides what `/` and `<` are.
    let mut value = true;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' || blank(c as char) {
            i += 1;
            continue;
        }
        let start = i;
        let next = b.get(i + 1).copied().unwrap_or(0);
        let inside = nest.last();
        let child = matches!(inside, Some(Nest::Child(..)));
        let in_tag = matches!(inside, Some(Nest::Tag(..)));
        let comment = !child && c == b'/' && matches!(next, b'/' | b'*')
            || i == 0 && c == b'#' && next == b'!';
        let kind = if comment {
            let end = if next == b'*' {
                after(b, i + 2, b"*/")
            } else {
                let end = line_end(b, i);
                Some(end - b[..end].ends_with(b"\r") as usize)
            };
            let Some(end) = end else {
                return (out, Some(start));
            };
            i = end;
            Kind::Comment
        } else if c == b'{' {
            nest.push(Nest::Bracket(c, i, false));
            i += 1;
            value = true;
            Kind::Open(c)
        } else if child && c == b'<' && next == b'/' {
            let Some(end) = after(b, i, b">") else {
                return (out, Some(start));
            };
            let name = text[i + 2..end - 1].trim();
            match nest.pop() {
                Some(Nest::Child(from, to))
                    if text[from + 1..to].split('<').next() == Some(name) => {}
                _ => return (out, Some(start)),
            }
            i = end;
            value = false;
            Kind::Shut
        } else if c == b'<'
            && !in_tag
            && (child || jsx && value)
            && let Some(end) = tag(text, i)
        {
            nest.push(Nest::Tag(i, end));
            i = end;
            Kind::Tag
        } else if child {
            i += 1;
            while i < b.len() && !b" \t\r\n\x0b\x0c{<".contains(&b[i]) {
                i += 1;
            }
            Kind::Text
        } else if in_tag {
            match c {
                b'>' => {
                    i += 1;
                    if let Some(Nest::Tag(from, to)) = nest.pop() {
                        nest.push(Nest::Child(from, to));
                    }
                    Kind::TagEnd
                }
                b'/' if next == b'>' => {
                    i += 2;
                    nest.pop();
                    value = false;
                    Kind::TagShut
                }
                b'"' | b'\'' => {
                    let Some(end) = after(b, i + 1, &[c]) else {
                        return (out, Some(start));
                    };
                    i = end;
                    Kind::Text
                }
                b'=' => {
                    i += 1;
                    Kind::Op
                }
                _ => {
                    i += 1;
                    while i < b.len() && !b" \t\r\n\x0b\x0c=>/{\"'".contains(&b[i]) {
                        i += 1;
                    }
                    Kind::Word
                }
            }
        } else {
            let last = out.iter().rev().find(|t| t.kind != Kind::Comment).copied();
            let touching = last.is_some_and(|t| t.end == i);
            let after_dot = last.is_some_and(|t| t.kind == Kind::Dot);
            match c {
                b'"' | b'\'' | b'`' => {
                    let end = if c == b'`' {
                        template(b, i + 1, 0)
                    } else {
                        string(b, i)
                    };
                    let Some(end) = end else {
                        return (out, Some(start));
                    };
                    i = end;
                    value = false;
                    Kind::Text
                }
                b'(' | b'[' => {
                    let header = c == b'('
                        && last.is_some_and(|t| {
                            matches!(t.text(text), "if" | "while" | "for" | "await")
                        })
                        && !after_dot;
                    nest.push(Nest::Bracket(c, i, header));
                    i += 1;
                    value = true;
                    Kind::Open(c)
                }
                b')' | b']' | b'}' => {
                    let open = match c {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    match nest.pop() {
                        Some(Nest::Bracket(o, _, header)) if o == open => value = header,
                        _ => return (out, Some(start)),
                    }
                    i += 1;
                    Kind::Close(open)
                }
                b'0'..=b'9' | b'.' if c != b'.' || next.is_ascii_digit() => {
                    i += 1;
                    while i < b.len() && (name_char(b[i]) || b[i] == b'.') {
                        i += 1;
                    }
                    value = false;
                    Kind::Text
                }
                b'.' => {
                    i += if b[i..].starts_with(b"...") { 3 } else { 1 };
                    value = true;
                    Kind::Dot
                }
                b',' | b';' => {
                    i += 1;
                    value = true;
                    if c == b',' { Kind::Comma } else { Kind::Semi }
                }
                _ if name_char(c) || matches!(c, b'#' | b'@') => {
                    i += 1;
                    while i < b.len() && name_char(b[i]) {
                        i += 1;
                    }
                    value = !after_dot && before_value(&text[start..i]);
                    Kind::Word
                }
                b'!' if !value && touching && next != b'=' => {
                    i += 1;
                    Kind::Word
                }
                b'/' if (value
                    || last.is_some_and(|t| t.kind == Kind::Close(b'{'))
                        && text[..i]
                            .rsplit('\n')
                            .next()
                            .is_some_and(|s| s.chars().all(blank)))
                    && let Some(end) = regex(b, i) =>
                {
                    i = end;
                    value = false;
                    Kind::Text
                }
                _ => {
                    let pair = [c, next];
                    let two = matches!(&pair, b"=>" | b"++" | b"--" | b"?." | b"!=");
                    i += 1 + two as usize;
                    if &pair != b"++" && &pair != b"--" {
                        value = true;
                    }
                    if &pair == b"?." { Kind::Dot } else { Kind::Op }
                }
            }
        };
        // A stray byte of a longer character never splits it.
        while !text.is_char_boundary(i.min(text.len())) {
            i += 1;
        }
        i = i.min(text.len());
        out.push(Token {
            kind,
            start,
            end: i,
        });
    }
    let open = nest.last().map(|n| match n {
        Nest::Bracket(_, at, _) | Nest::Tag(at, _) | Nest::Child(at, _) => *at,
    });
    (out, open)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    Root,
    /// A bracket, and whether it holds a list or a value: parentheses,
    /// square brackets and the braces of JSX. The others hold statements.
    Bracket(bool),
    /// Type arguments.
    Angle,
    Tag,
    Child,
}

/// The word before a parenthesis that says what comes after it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Header {
    #[default]
    None,
    If,
    Loop,
    Switch,
}

struct Frame {
    shape: Shape,
    /// The line it was opened on.
    base: Base,
    /// The braces of a `switch`.
    switch: bool,
    /// The statement being read: its line and first token.
    stmt: Option<(Base, usize)>,
    prev: Option<usize>,
    /// Lines of the `if`s that an `else` could belong to.
    ifs: Vec<Base>,
    /// The line of a header whose statement comes next.
    body: Option<Base>,
    /// A header word was read, on this line.
    header: (Header, Base),
    /// What the parenthesis itself is the header of.
    of: (Header, Base),
    switching: bool,
    /// `do`s that still want their `while`.
    doing: usize,
}

impl Frame {
    fn new(shape: Shape, base: Base) -> Self {
        Self {
            shape,
            base,
            switch: false,
            stmt: None,
            prev: None,
            ifs: Vec::new(),
            body: None,
            header: Default::default(),
            of: Default::default(),
            switching: false,
            doing: 0,
        }
    }
}

struct Run<'a> {
    text: &'a str,
    tokens: &'a [Token],
    unit: usize,
    /// Never empty: the first frame is the file.
    stack: Vec<Frame>,
    /// The line being read, or the one its last closed bracket was opened on.
    line: Base,
    /// The line starts with the `?` or `:` of a conditional, or the like.
    branch: bool,
}

impl<'a> Run<'a> {
    fn top(&mut self) -> &mut Frame {
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    fn word(&self, i: usize) -> &'a str {
        match self.tokens.get(i) {
            Some(t) if matches!(t.kind, Kind::Word | Kind::Op) => t.text(self.text),
            _ => "",
        }
    }

    fn labels(&self, i: usize) -> bool {
        matches!(self.word(i), "case" | "default")
    }

    fn pop(&mut self) -> Frame {
        if self.stack.len() > 1 {
            self.stack
                .pop()
                .unwrap_or_else(|| Frame::new(Shape::Root, Base::default()))
        } else {
            Frame::new(Shape::Root, Base::default())
        }
    }

    /// Does token `i` close the frame on top?
    fn closes(&mut self, i: usize) -> bool {
        match self.tokens[i].kind {
            Kind::Close(_) | Kind::TagEnd | Kind::TagShut | Kind::Shut => true,
            Kind::Op => self.top().shape == Shape::Angle && self.word(i) == ">",
            _ => false,
        }
    }

    /// Does the `<` at token `i` open type arguments? A name touches it,
    /// and its `>` comes before anything that types do not have.
    fn arguments(&self, i: usize) -> bool {
        let touches = |i: usize| {
            let (a, b) = (self.tokens[i], self.tokens[i + 1]);
            a.end == b.start
        };
        if i == 0 || self.tokens[i - 1].kind != Kind::Word || !touches(i - 1) {
            return false;
        }
        let (mut angles, mut brackets) = (0, 0);
        for n in i..self.tokens.len() {
            match self.tokens[n].kind {
                Kind::Open(_) => brackets += 1,
                Kind::Close(_) if brackets == 0 => return false,
                Kind::Close(_) => brackets -= 1,
                Kind::Semi if brackets == 0 => return false,
                Kind::Op if brackets == 0 => match self.word(n) {
                    "<" => angles += 1,
                    ">" if angles == 1 => return true,
                    ">" => angles -= 1,
                    "&" | "|" if self.word(n + 1) == self.word(n) && touches(n) => return false,
                    "+" | "*" | "/" | "%" => return false,
                    _ => {}
                },
                _ => {}
            }
        }
        false
    }

    /// The columns of a statement in the frame on top.
    fn level(&mut self, label: bool) -> usize {
        let unit = self.unit;
        let f = self.top();
        match f.shape {
            Shape::Root => 0,
            _ => f.base.now + unit + if f.switch && !label { unit } else { 0 },
        }
    }

    /// Does token `i`, first on its line, go on with the statement?
    fn continues(&mut self, i: usize) -> bool {
        let Some(p) = self.top().prev else {
            return true;
        };
        let prev = self.tokens[p];
        let open = match prev.kind {
            Kind::Op => !matches!(self.word(p), "++" | "--" | ">"),
            Kind::Dot | Kind::Comma => true,
            Kind::Word => matches!(
                self.word(p),
                "extends"
                    | "implements"
                    | "instanceof"
                    | "new"
                    | "typeof"
                    | "await"
                    | "in"
                    | "of"
                    | "as"
                    | "satisfies"
                    | "from"
                    | "keyof"
                    | "case"
            ),
            _ => false,
        };
        let t = self.tokens[i];
        open || match t.kind {
            Kind::Dot => t.text(self.text) != "...",
            Kind::Op => match self.word(i) {
                "++" | "--" | "!" | "~" | "<" => false,
                "*" => prev.kind != Kind::Close(b'{'),
                _ => true,
            },
            Kind::Word => matches!(
                self.word(i),
                "extends" | "implements" | "instanceof" | "as" | "satisfies" | "from"
            ),
            _ => false,
        }
    }

    /// The columns for a line whose first token is `i`.
    fn place(&mut self, i: usize, was: Option<usize>) -> usize {
        let unit = self.unit;
        let brace = self.tokens[i].kind == Kind::Open(b'{');
        let level = self.level(self.labels(i));
        let goes_on = self.continues(i);
        let otherwise = self.word(i) == "else";
        let flush = brace || self.word(i) == ">";
        let line = |i: usize| self.text[..self.tokens[i].start].rsplit('\n').next();
        let first = self.stack[self.stack.len() - 1].stmt.map(|s| s.1);
        let own_line = first.and_then(line).is_some_and(|l| l.chars().all(blank));
        let f = self.top();
        // The parts of a condition on lines of its own may be flush.
        let list = matches!(f.shape, Shape::Bracket(true) | Shape::Angle);
        let least = if flush || list && own_line { 0 } else { unit };
        if matches!(f.shape, Shape::Tag | Shape::Child) {
            return level;
        }
        let now = if otherwise && let Some(line) = f.ifs.pop() {
            f.body = None;
            line.now
        } else if let Some(header) = f.body.take() {
            if brace {
                return header.now;
            }
            header.now + unit
        } else if let Some((base, _)) = f.stmt
            && goes_on
        {
            return base.carry(was.unwrap_or(0), least);
        } else {
            f.ifs.clear();
            level
        };
        let was = was.unwrap_or(now);
        f.stmt = Some((Base { was, now }, i));
        now
    }

    /// Token `i` is further along its line.
    fn follow(&mut self, i: usize) {
        let line = self.line;
        let brace = self.tokens[i].kind == Kind::Open(b'{');
        let otherwise = self.word(i) == "else";
        let f = self.top();
        if otherwise {
            f.ifs.pop();
        }
        let body = f.body.take().is_some();
        if body && !brace || f.stmt.is_none() {
            f.stmt = Some((line, i));
        }
    }

    /// A list of declarations goes on after a comma.
    fn lists(&mut self, comma: usize) -> bool {
        let Some((_, first)) = self.top().stmt else {
            return false;
        };
        let second = self.tokens.get(first + 1).map(|t| t.kind);
        let named = matches!(second, Some(Kind::Word | Kind::Open(b'{' | b'[')));
        named
            && first + 1 < comma
            && matches!(
                self.word(first),
                "let"
                    | "const"
                    | "var"
                    | "class"
                    | "interface"
                    | "abstract"
                    | "export"
                    | "declare"
                    | "import"
            )
    }

    fn shut(&mut self, i: usize) -> Frame {
        let f = self.pop();
        self.branch &= f.base == self.line;
        self.line = f.base;
        self.top().prev = Some(i);
        f
    }

    /// What token `i` means for the ones after it. `next`: the columns of
    /// the next token, when it is on another line.
    fn take(&mut self, i: usize, next: Option<usize>) {
        let line = self.line;
        let t = self.tokens[i];
        let word = self.word(i);
        let header = std::mem::take(&mut self.top().header);
        match t.kind {
            Kind::Open(c) => {
                // Prettier aligns the arguments of a branch with its value.
                let aligned = next.is_some_and(|n| n >= line.was + self.unit + 2);
                let step = if self.branch && aligned { 2 } else { 0 };
                let mut base = Base {
                    was: line.was + step,
                    now: line.now + step,
                };
                // The body of a class goes under its first line.
                let top = self.stack.len() - 1;
                if c == b'{'
                    && let Some((start, first)) = self.stack[top].stmt
                {
                    let named = |i| matches!(self.word(i), "class" | "interface");
                    if (first..first + 4).any(named) {
                        base = start;
                    }
                }
                let markup = matches!(self.top().shape, Shape::Tag | Shape::Child);
                let mut f = Frame::new(Shape::Bracket(c != b'{' || markup), base);
                f.of = header;
                let top = self.top();
                f.switch = c == b'{' && std::mem::take(&mut top.switching);
                self.stack.push(f);
            }
            Kind::Close(_) => {
                let f = self.shut(i);
                let top = self.top();
                match f.of {
                    (Header::If, line) => {
                        top.ifs.push(line);
                        top.body = Some(line);
                    }
                    (Header::Loop, line) => top.body = Some(line),
                    (Header::Switch, _) => top.switching = true,
                    _ => {}
                }
            }
            Kind::Tag => self.stack.push(Frame::new(Shape::Tag, line)),
            Kind::TagEnd => {
                let f = self.pop();
                self.stack.push(Frame::new(Shape::Child, f.base));
            }
            Kind::TagShut | Kind::Shut => {
                self.shut(i);
            }
            Kind::Semi | Kind::Comma => {
                let keep = t.kind == Kind::Comma && self.lists(i);
                let top = self.top();
                if !keep {
                    top.stmt = None;
                }
                top.body = None;
                top.prev = Some(i);
            }
            Kind::Op => {
                let label = {
                    let first = self.top().stmt.map(|s| s.1);
                    word == ":" && self.top().switch && first.is_some_and(|f| self.labels(f))
                };
                let top = self.top();
                top.prev = Some(i);
                if label {
                    top.stmt = None;
                }
                if word == ">" && top.shape == Shape::Angle {
                    self.shut(i);
                } else if word == "<" && self.arguments(i) {
                    self.stack.push(Frame::new(Shape::Angle, line));
                }
            }
            Kind::Word => {
                let key = self.word(i + 1) == ":" && !matches!(word, "default");
                let first = self.top().stmt.is_some_and(|s| s.1 == i);
                let member = |p: usize| self.tokens[p].kind == Kind::Dot;
                let member = self.stack[self.stack.len() - 1].prev.is_some_and(member);
                let top = self.top();
                top.prev = Some(i);
                if key || member {
                    return;
                }
                match word {
                    "if" => top.header = (Header::If, line),
                    "for" => top.header = (Header::Loop, line),
                    "while" if top.doing > 0 => top.doing -= 1,
                    "while" => top.header = (Header::Loop, line),
                    "switch" => top.header = (Header::Switch, line),
                    "await" => top.header = header,
                    "do" if first => {
                        top.doing += 1;
                        top.body = Some(line);
                    }
                    "else" => top.body = Some(line),
                    _ => {}
                }
            }
            Kind::Dot | Kind::Text | Kind::Comment => self.top().prev = Some(i),
        }
    }
}

pub(super) fn format(text: &str, jsx: bool, indent: Indent) -> Result<Vec<String>, usize> {
    let (tokens, broken) = lex(text, jsx);
    if let Some(at) = broken {
        return Err(at);
    }
    let mut sheet = Sheet::new(text, indent);
    let mut run = Run {
        text,
        tokens: &tokens,
        unit: sheet.unit(),
        stack: vec![Frame::new(Shape::Root, Base::default())],
        line: Base::default(),
        branch: false,
    };
    // Lines that hold only a comment go where the next line goes.
    let mut comments: Vec<usize> = Vec::new();
    let mut last = None;
    for (i, t) in tokens.iter().enumerate() {
        let (line, end) = sheet.cover(t.start, t.end);
        if t.kind == Kind::Comment {
            if sheet.leads(t.start) {
                comments.push(line);
            }
            continue;
        }
        let closes = run.closes(i);
        if last.is_none_or(|l| line > l) {
            let was = (!sheet.stays(line)).then(|| sheet.was(line));
            let now = if closes {
                run.top().base.now
            } else {
                run.place(i, was)
            };
            let inner = closes || run.top().switch && run.labels(i);
            let inner = inner.then(|| run.level(false));
            for c in comments.drain(..).filter(|c| *c < line) {
                let deeper = closes || was.is_some_and(|was| sheet.was(c) > was);
                sheet.place(c, inner.filter(|_| deeper).unwrap_or(now));
            }
            run.line = Base {
                was: was.unwrap_or(now),
                now,
            };
            run.branch = matches!(run.word(i), "?" | ":" | "|" | "&");
            sheet.place(line, now);
        } else if !closes {
            run.follow(i);
        }
        let next = tokens
            .get(i + 1)
            .filter(|n| text[t.end..n.start].contains('\n'));
        let next = next.map(|n| {
            let line = sheet.line(n.start);
            sheet.was(line)
        });
        run.take(i, next);
        last = Some(end);
    }
    for c in comments {
        sheet.place(c, 0);
    }
    Ok(sheet.finish())
}
