//! Markdown (CommonMark and GitHub's extensions) with inline HTML, into the
//! blocks the renderer draws. pulldown-cmark reads the Markdown; both it and
//! the HTML tags drive one builder, so either may wrap the other.
use super::html::{self, Token, attr};
use super::{Block, Image, Ink, Inline, Item, Marks, Span, Table, autolink, callouts};
use egui::Align;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag as Md, TagEnd};
use std::sync::Arc;

pub type Inlines = Vec<Inline>;

/// Parse markdown into blocks.
pub fn parse_blocks(src: &str) -> Vec<Block> {
    let src = callouts::preprocess(&strip_ansi(src));
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let mut b = Builder::default();
    for event in Parser::new_ext(&src, options) {
        b.event(event);
    }
    b.finish()
}

/// One run of text without block structure (table cells, short labels).
pub fn parse_inline(src: &str) -> Inlines {
    // Behind a comma a leading mark is text, not a list or a heading.
    let mut out = flatten(parse_blocks(&format!(",{}", src.trim_start())));
    if let Some(Inline::Text(first)) = out.first_mut() {
        first.text.remove(0);
        if first.text.is_empty() {
            out.remove(0);
        }
    }
    out
}

/// Terminal colours are dropped.
fn strip_ansi(src: &str) -> std::borrow::Cow<'_, str> {
    if !src.contains('\u{1b}') {
        return src.into();
    }
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find('\u{1b}') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(body) = rest.strip_prefix('[') {
            rest = body
                .find(|c: char| ('@'..='~').contains(&c))
                .map_or("", |end| &body[end + 1..]);
        }
    }
    out.push_str(rest);
    out.into()
}

#[derive(Debug, Default, Clone, PartialEq)]
enum Tag {
    #[default]
    Root,
    Paragraph,
    Heading(u8),
    List(Option<u64>),
    Item(Option<bool>),
    Quote,
    Pre {
        lang: String,
    },
    Table(Vec<Align>),
    Row {
        head: bool,
    },
    Cell,
    Div,
    Callout,
    CalloutHead,
    Details {
        open: bool,
    },
    Summary,
    Footnote(String),
}

impl Tag {
    /// Text cannot sit directly in these.
    fn structural(&self) -> bool {
        matches!(self, Self::List(_) | Self::Table(_) | Self::Row { .. })
    }
}

#[derive(Default)]
struct Frame {
    tag: Tag,
    align: Option<Align>,
    blocks: Vec<Block>,
    inlines: Inlines,
    items: Vec<Item>,
    header: Vec<Inlines>,
    rows: Vec<Vec<Inlines>>,
    summary: Inlines,
    code: String,
    /// Inline styles open when this began.
    styles: usize,
}

struct Style {
    name: String,
    marks: Marks,
    link: Option<Arc<str>>,
}

#[derive(Default)]
struct Builder {
    stack: Vec<Frame>,
    root: Frame,
    styles: Vec<Style>,
    /// The image being read, and its alt text so far.
    image: Option<(Image, String)>,
    html: Option<String>,
    /// Inside a script or style.
    mute: bool,
    notes: Vec<String>,
    definitions: Vec<(String, Vec<Block>)>,
}

impl Builder {
    fn top(&mut self) -> &mut Frame {
        self.stack.last_mut().unwrap_or(&mut self.root)
    }

    fn marks(&self) -> Marks {
        self.styles.last().map_or(Marks::default(), |s| s.marks)
    }

    fn link(&self) -> Option<Arc<str>> {
        self.styles.last().and_then(|s| s.link.clone())
    }

    fn push(&mut self, inline: Inline) {
        let frame = self.top();
        if frame.tag.structural() {
            // Stray text in a table or list goes before it, as in HTML.
            if matches!(&inline, Inline::Text(s) if s.text.trim().is_empty()) {
                return;
            }
            let at = self.stack.iter().rposition(|f| !f.tag.structural());
            match at {
                Some(i) => self.stack[i].inlines.push(inline),
                None => self.root.inlines.push(inline),
            }
            return;
        }
        if let (Some(Inline::Text(last)), Inline::Text(new)) = (frame.inlines.last_mut(), &inline)
            && last.marks == new.marks
            && last.link == new.link
        {
            last.text.push_str(&new.text);
            return;
        }
        frame.inlines.push(inline);
    }

    fn text(&mut self, text: &str) {
        if self.mute {
            return;
        }
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(text);
            return;
        }
        if matches!(self.top().tag, Tag::Pre { .. }) {
            self.top().code.push_str(text);
            return;
        }
        let (marks, link) = (self.marks(), self.link());
        self.push(Inline::Text(Span {
            text: text.into(),
            marks,
            link,
        }));
    }

    fn style(&mut self, name: &str, change: impl FnOnce(&mut Marks)) {
        let (mut marks, link) = (self.marks(), self.link());
        change(&mut marks);
        self.styles.push(Style {
            name: name.into(),
            marks,
            link,
        });
    }

    fn open_link(&mut self, url: &str) {
        self.style("a", |m| m.ink = Ink::Link);
        if let Some(s) = self.styles.last_mut() {
            s.link = Some(url.into());
        }
    }

    fn unstyle(&mut self, name: &str) {
        let base = self.top().styles;
        if let Some(i) = self.styles[base..].iter().rposition(|s| s.name == name) {
            self.styles.truncate(base + i);
        }
    }

    /// Close the loose text of the current block.
    fn flush(&mut self) {
        let frame = self.top();
        let text = tidy(std::mem::take(&mut frame.inlines));
        if !text.is_empty() {
            let block = match frame.tag {
                Tag::Paragraph => Block::Paragraph(text),
                Tag::Heading(level) => Block::Heading { level, text },
                Tag::CalloutHead => Block::CalloutHead(text),
                _ => Block::Text(text),
            };
            frame.blocks.push(block);
        }
    }

    fn open(&mut self, tag: Tag, align: Option<Align>) {
        if matches!(self.top().tag, Tag::Paragraph) {
            // A block ends an open HTML paragraph.
            self.close();
        }
        if !self.top().tag.structural() {
            self.flush();
        }
        self.stack.push(Frame {
            tag,
            align,
            styles: self.styles.len(),
            ..Default::default()
        });
    }

    /// Finish the innermost block and hand it to its parent.
    fn close(&mut self) {
        if !self.top().tag.structural() {
            self.flush();
        }
        let Some(mut f) = self.stack.pop() else {
            return;
        };
        self.styles.truncate(f.styles);
        let parent = self.stack.last_mut().unwrap_or(&mut self.root);
        let mut blocks = std::mem::take(&mut f.blocks);
        match f.tag {
            Tag::Item(task) => {
                let item = Item { task, body: blocks };
                if matches!(parent.tag, Tag::List(_)) {
                    parent.items.push(item);
                } else {
                    parent.blocks.push(Block::List {
                        start: None,
                        items: vec![item],
                    });
                }
                return;
            }
            Tag::Row { head } => {
                if head && parent.header.is_empty() {
                    parent.header = f.header;
                } else if !f.header.is_empty() {
                    parent.rows.push(f.header);
                }
                return;
            }
            Tag::Cell => {
                parent.header.push(flatten(blocks));
                return;
            }
            Tag::Summary => {
                parent.summary = flatten(blocks);
                return;
            }
            Tag::Footnote(name) => {
                self.definitions.push((name, blocks));
                return;
            }
            Tag::List(start) => {
                if !f.items.is_empty() {
                    let items = f.items;
                    blocks.push(Block::List { start, items });
                }
            }
            Tag::Quote => blocks = vec![Block::Quote(blocks)],
            Tag::Pre { lang } => {
                let code = f.code.trim_end_matches('\n').to_string();
                blocks = vec![Block::Code { lang, code }];
            }
            Tag::Table(align) => {
                if !(f.header.is_empty() && f.rows.is_empty()) {
                    blocks.push(Block::Table(Table {
                        align,
                        header: f.header,
                        rows: f.rows,
                    }));
                }
            }
            Tag::Callout => blocks = vec![Block::Callout(blocks)],
            Tag::Details { open } => {
                blocks = vec![Block::Details {
                    summary: f.summary,
                    open,
                    body: blocks,
                }];
            }
            Tag::Root | Tag::Paragraph | Tag::Heading(_) | Tag::Div | Tag::CalloutHead => {}
        }
        match f.align {
            Some(align) if !blocks.is_empty() => parent.blocks.push(Block::Aligned(align, blocks)),
            _ => parent.blocks.append(&mut blocks),
        }
    }

    /// Close blocks up to the nearest one that matches, unless `stop` is met.
    fn close_to(&mut self, find: impl Fn(&Tag) -> bool, stop: impl Fn(&Tag) -> bool) {
        for (depth, f) in self.stack.iter().rev().enumerate() {
            if find(&f.tag) {
                for _ in 0..=depth {
                    self.close();
                }
                return;
            }
            if stop(&f.tag) {
                return;
            }
        }
    }

    fn event(&mut self, event: Event<'_>) {
        if let Some(html) = &mut self.html {
            match event {
                Event::Html(s) | Event::Text(s) => html.push_str(&s),
                Event::End(TagEnd::HtmlBlock) => {
                    let html = self.html.take().unwrap_or_default();
                    self.feed(&html);
                }
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(s) => self.text(&s),
            Event::Code(s) => {
                if self.image.is_some() {
                    self.text(&s);
                } else {
                    self.style("code", |m| m.code = true);
                    self.text(&s);
                    self.styles.pop();
                }
            }
            Event::Html(s) | Event::InlineHtml(s) => self.feed(&s),
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.push(Inline::Break),
            Event::Rule => {
                self.flush();
                self.top().blocks.push(Block::Rule);
            }
            Event::TaskListMarker(done) => self.task(done),
            Event::FootnoteReference(name) => {
                let known = self.notes.iter().position(|n| **n == *name);
                let n = known.unwrap_or_else(|| {
                    self.notes.push(name.to_string());
                    self.notes.len() - 1
                });
                self.style("note", |m| {
                    m.raised = Some(true);
                    m.ink = Ink::Link;
                });
                self.text(&(n + 1).to_string());
                self.styles.pop();
            }
            Event::InlineMath(s) | Event::DisplayMath(s) => self.text(&s),
        }
    }

    fn task(&mut self, done: bool) {
        let item = self.stack.iter_mut().rev();
        for f in item {
            if let Tag::Item(task) = &mut f.tag {
                *task = Some(done);
                return;
            }
        }
    }

    fn start(&mut self, tag: Md<'_>) {
        match tag {
            Md::Paragraph => self.open(Tag::Paragraph, None),
            Md::Heading { level, .. } => self.open(Tag::Heading(level as u8), None),
            Md::BlockQuote(_) => self.open(Tag::Quote, None),
            Md::CodeBlock(kind) => {
                let lang = match &kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or(""),
                    CodeBlockKind::Indented => "",
                };
                self.open(Tag::Pre { lang: lang.into() }, None);
            }
            Md::HtmlBlock => {
                self.html = Some(String::new());
            }
            Md::List(start) => self.open(Tag::List(start), None),
            Md::Item => self.open(Tag::Item(None), None),
            Md::FootnoteDefinition(name) => self.open(Tag::Footnote(name.to_string()), None),
            Md::Table(align) => {
                let align = align
                    .iter()
                    .map(|a| match a {
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::Max,
                        Alignment::None | Alignment::Left => Align::Min,
                    })
                    .collect();
                self.open(Tag::Table(align), None);
            }
            Md::TableHead => self.open(Tag::Row { head: true }, None),
            Md::TableRow => self.open(Tag::Row { head: false }, None),
            Md::TableCell => self.open(Tag::Cell, None),
            Md::Emphasis => self.style("em", em),
            Md::Strong => self.style("strong", strong),
            Md::Strikethrough => self.style("del", |m| m.strike = true),
            Md::Link { dest_url, .. } => self.open_link(&dest_url),
            Md::Image { dest_url, .. } => {
                let image = Image {
                    url: dest_url.to_string(),
                    link: self.link(),
                    ..Default::default()
                };
                self.image = Some((image, String::new()));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Emphasis => self.unstyle("em"),
            TagEnd::Strong => self.unstyle("strong"),
            TagEnd::Strikethrough => self.unstyle("del"),
            TagEnd::Link => self.unstyle("a"),
            TagEnd::Image => {
                if let Some((mut image, alt)) = self.image.take() {
                    image.alt = alt;
                    self.push(Inline::Image(image));
                }
            }
            // An HTML block inside may have ended the paragraph already.
            TagEnd::Paragraph => self.close_to(|t| *t == Tag::Paragraph, |t| *t != Tag::Div),
            TagEnd::Heading(level) => {
                let level = level as u8;
                self.close_to(|t| *t == Tag::Heading(level), |_| false);
            }
            TagEnd::BlockQuote(_) => self.close_to(|t| *t == Tag::Quote, |_| false),
            TagEnd::CodeBlock => self.close(),
            TagEnd::List(_) => self.close_to(|t| matches!(t, Tag::List(_)), |_| false),
            TagEnd::Item => self.close_to(|t| matches!(t, Tag::Item(_)), |_| false),
            TagEnd::FootnoteDefinition => {
                self.close_to(|t| matches!(t, Tag::Footnote(_)), |_| false);
            }
            TagEnd::Table => self.close_to(|t| matches!(t, Tag::Table(_)), |_| false),
            TagEnd::TableHead | TagEnd::TableRow => {
                self.close_to(|t| matches!(t, Tag::Row { .. }), |_| false);
            }
            TagEnd::TableCell => self.close_to(|t| *t == Tag::Cell, |_| false),
            _ => {}
        }
    }

    fn feed(&mut self, src: &str) {
        for token in html::tokens(src) {
            match token {
                Token::Text(s) => self.text(&s),
                Token::Open { name, attrs } => self.open_html(&name, attrs),
                Token::Close(name) => self.close_html(&name),
            }
        }
    }

    fn open_html(&mut self, name: &str, attrs: &str) {
        let class = attr(attrs, "class").unwrap_or_default();
        let align = attr(attrs, "align").and_then(|a| match a.to_ascii_lowercase().as_str() {
            "center" | "middle" => Some(Align::Center),
            "right" => Some(Align::Max),
            _ => None,
        });
        let in_table = |t: &Tag| matches!(t, Tag::Table(_));
        match name {
            "b" => self.style(name, |m| m.strong = true),
            "strong" => self.style(name, strong),
            "em" => self.style(name, em),
            "i" | "var" => self.style(name, |m| m.em = true),
            "s" | "strike" | "del" => self.style(name, |m| m.strike = true),
            "ins" => self.style(name, |m| m.under = true),
            "code" | "tt" | "samp" => self.style(name, |m| m.code = true),
            "kbd" => self.style(name, |m| m.key = true),
            "sub" | "sup" => self.style(name, |m| m.raised = Some(name == "sup")),
            "q" => {
                self.text("“");
                self.style(name, |_| {});
            }
            "span" => self.style(name, |m| m.icon |= class == "cc-callout-icon"),
            "a" => match attr(attrs, "href") {
                Some(url) => self.open_link(&url),
                None => self.style("a", |_| {}),
            },
            "br" => self.push(Inline::Break),
            "img" => {
                let size = |key| attr(attrs, key)?.trim_end_matches("px").parse::<f32>().ok();
                let image = Image {
                    alt: attr(attrs, "alt").unwrap_or_default(),
                    url: attr(attrs, "src").unwrap_or_default(),
                    link: self.link(),
                    width: size("width").filter(|w| *w > 0.0),
                    height: size("height").filter(|h| *h > 0.0),
                };
                self.push(Inline::Image(image));
            }
            "script" | "style" => self.mute = true,
            "input" => self.task(attrs.contains("checked")),
            "hr" => {
                self.flush();
                let rule = if class == "cc-callout-rule" {
                    Block::CalloutRule
                } else {
                    Block::Rule
                };
                self.top().blocks.push(rule);
            }
            "p" => self.open(Tag::Paragraph, align),
            "div" | "section" | "dl" | "dt" | "dd" => {
                let tag = match class.as_str() {
                    "cc-callout" => Tag::Callout,
                    "cc-callout-header" => Tag::CalloutHead,
                    _ => Tag::Div,
                };
                self.open(tag, align);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.open(Tag::Heading(name.as_bytes()[1] - b'0'), align);
            }
            "ul" => self.open(Tag::List(None), None),
            "ol" => {
                let start = attr(attrs, "start").and_then(|s| s.parse().ok());
                self.open(Tag::List(Some(start.unwrap_or(1))), None);
            }
            "li" => {
                self.close_to(|t| matches!(t, Tag::Item(_)), |t| matches!(t, Tag::List(_)));
                self.open(Tag::Item(None), None);
            }
            "blockquote" => self.open(Tag::Quote, None),
            "pre" => self.open(
                Tag::Pre {
                    lang: String::new(),
                },
                None,
            ),
            "details" => {
                let open = attrs.split_whitespace().any(|a| a.starts_with("open"));
                self.open(Tag::Details { open }, None);
            }
            "summary" => self.open(Tag::Summary, None),
            "table" => self.open(Tag::Table(Vec::new()), None),
            "tr" if self.stack.iter().any(|f| in_table(&f.tag)) => {
                self.close_to(|t| matches!(t, Tag::Row { .. }), in_table);
                self.open(Tag::Row { head: false }, None);
            }
            "td" | "th" if self.stack.iter().any(|f| matches!(f.tag, Tag::Row { .. })) => {
                self.close_to(|t| *t == Tag::Cell, in_table);
                if name == "th"
                    && let Some(Frame {
                        tag: Tag::Row { head },
                        header,
                        ..
                    }) = self.stack.last_mut()
                {
                    *head |= header.is_empty();
                }
                self.open(Tag::Cell, None);
            }
            _ => {}
        }
    }

    fn close_html(&mut self, name: &str) {
        let list = |t: &Tag| matches!(t, Tag::List(_));
        let table = |t: &Tag| matches!(t, Tag::Table(_));
        match name {
            "q" => {
                self.unstyle(name);
                self.text("”");
            }
            "script" | "style" => self.mute = false,
            "p" => self.close_to(|t| *t == Tag::Paragraph, |t| *t != Tag::Paragraph),
            "div" | "section" | "dl" | "dt" | "dd" => self.close_to(
                |t| matches!(t, Tag::Div | Tag::Callout | Tag::CalloutHead),
                |t| list(t) || table(t),
            ),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.close_to(|t| matches!(t, Tag::Heading(_)), |_| false);
            }
            "ul" | "ol" => self.close_to(list, |_| false),
            "li" => self.close_to(|t| matches!(t, Tag::Item(_)), list),
            "blockquote" => self.close_to(|t| *t == Tag::Quote, |_| false),
            "pre" => self.close_to(|t| matches!(t, Tag::Pre { .. }), |_| false),
            "details" => self.close_to(|t| matches!(t, Tag::Details { .. }), |_| false),
            "summary" => self.close_to(|t| *t == Tag::Summary, |_| false),
            "table" => self.close_to(table, |_| false),
            "tr" => self.close_to(|t| matches!(t, Tag::Row { .. }), table),
            "td" | "th" => self.close_to(|t| *t == Tag::Cell, table),
            _ => self.unstyle(name),
        }
    }

    fn finish(mut self) -> Vec<Block> {
        while !self.stack.is_empty() {
            self.close();
        }
        self.flush();
        let mut items = Vec::new();
        for name in &self.notes {
            let found = self.definitions.iter().position(|(n, _)| n == name);
            let body = found.map(|i| std::mem::take(&mut self.definitions[i].1));
            items.push(Item {
                task: None,
                body: body.unwrap_or_default(),
            });
        }
        if !items.is_empty() {
            self.root.blocks.push(Block::List {
                start: Some(1),
                items,
            });
        }
        self.root.blocks
    }
}

fn strong(m: &mut Marks) {
    m.strong = true;
    m.ink = Ink::Primary;
}

fn em(m: &mut Marks) {
    m.em = true;
    m.ink = Ink::Muted;
}

/// The text of blocks that must fit on one line, such as a table cell's.
fn flatten(blocks: Vec<Block>) -> Inlines {
    let mut out = Vec::new();
    for block in blocks {
        let text = match block {
            Block::Paragraph(t) | Block::Text(t) | Block::CalloutHead(t) => t,
            Block::Heading { text, .. } => text,
            Block::Aligned(_, b) | Block::Quote(b) | Block::Callout(b) => flatten(b),
            Block::Details { summary, body, .. } => {
                let mut text = summary;
                text.extend(flatten(body));
                text
            }
            Block::Code { code, .. } => vec![Inline::Text(Span {
                text: code,
                marks: Marks {
                    code: true,
                    ..Default::default()
                },
                link: None,
            })],
            Block::List { items, .. } => {
                let mut lines = Vec::new();
                for item in items {
                    lines.push(Inline::Break);
                    lines.push(Inline::Text(Span {
                        text: "• ".into(),
                        ..Default::default()
                    }));
                    lines.extend(flatten(item.body));
                }
                lines
            }
            Block::Table(_) | Block::Rule | Block::CalloutRule => continue,
        };
        if !out.is_empty() && !matches!(text.first(), Some(Inline::Break)) {
            out.push(Inline::Break);
        }
        out.extend(text);
    }
    if matches!(out.first(), Some(Inline::Break)) {
        out.remove(0);
    }
    out
}

/// Collapse white space as HTML does, and link bare addresses.
fn tidy(inlines: Inlines) -> Inlines {
    let mut out: Inlines = Vec::with_capacity(inlines.len());
    let mut space = true;
    for inline in inlines {
        match inline {
            Inline::Text(mut span) => {
                let mut text = String::with_capacity(span.text.len());
                for c in span.text.chars() {
                    let blank = c.is_ascii_whitespace();
                    if !(blank && space) {
                        text.push(if blank { ' ' } else { c });
                    }
                    space = blank;
                }
                if text.is_empty() {
                    continue;
                }
                span.text = text;
                if span.link.is_none() && !span.marks.code {
                    linked(span, &mut out);
                } else {
                    out.push(Inline::Text(span));
                }
            }
            Inline::Break => {
                trim_end(&mut out);
                space = true;
                out.push(Inline::Break);
            }
            image => {
                space = false;
                out.push(image);
            }
        }
    }
    while matches!(out.last(), Some(Inline::Break)) {
        out.pop();
    }
    trim_end(&mut out);
    out
}

fn trim_end(out: &mut Inlines) {
    if let Some(Inline::Text(last)) = out.last_mut() {
        let end = last.text.trim_end_matches(' ').len();
        last.text.truncate(end);
        if end == 0 {
            out.pop();
        }
    }
}

fn linked(span: Span, out: &mut Inlines) {
    let mut at = 0;
    for (range, url) in autolink::find(&span.text) {
        if range.start > at {
            out.push(Inline::Text(Span {
                text: span.text[at..range.start].into(),
                ..span.clone()
            }));
        }
        out.push(Inline::Text(Span {
            text: span.text[range.clone()].into(),
            marks: Marks {
                ink: Ink::Link,
                ..span.marks
            },
            link: Some(url.into()),
        }));
        at = range.end;
    }
    if at == 0 {
        out.push(Inline::Text(span));
    } else if at < span.text.len() {
        out.push(Inline::Text(Span {
            text: span.text[at..].into(),
            ..span
        }));
    }
}
