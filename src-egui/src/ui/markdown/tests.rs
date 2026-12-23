use super::*;

fn words(s: &str) -> Inlines {
    vec![Inline::Text(Span {
        text: s.into(),
        ..Default::default()
    })]
}

/// The text of `inlines`, with `*`, `_`, `~`, `+`, `` ` `` around marked runs.
fn show(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|i| match i {
            Inline::Break => "⏎".into(),
            Inline::Image(i) => format!("!{}<{}>", i.alt, i.url),
            Inline::Text(s) => {
                let m = s.marks;
                let mut out = s.text.clone();
                for (on, mark) in [
                    (m.code, "`"),
                    (m.strike, "~"),
                    (m.under, "+"),
                    (m.em, "_"),
                    (m.strong, "*"),
                    (m.key, "|"),
                    (m.raised == Some(true), "^"),
                ] {
                    if on {
                        out = format!("{mark}{out}{mark}");
                    }
                }
                match &s.link {
                    Some(url) => format!("[{out}]({url})"),
                    None => out,
                }
            }
        })
        .collect()
}

fn line(src: &str) -> String {
    show(&parse_inline(src))
}

#[test]
fn blocks_cover_common_markdown() {
    let md = "# Title\n\nSome **bold** text\nnext line\n\n- a\n- b\n  - c\n\n1. one\n\n> quote\n\n```rust\nfn main() {}\n```\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
    let b = parse_blocks(md);
    let text = words("Title");
    assert_eq!(b[0], Block::Heading { level: 1, text });
    let Block::Paragraph(p) = &b[1] else {
        panic!("{b:?}")
    };
    assert_eq!(show(p), "Some *bold* text next line");
    let Block::List { start: None, items } = &b[2] else {
        panic!("{b:?}")
    };
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].body, [Block::Text(words("a"))]);
    assert_eq!(items[1].body[0], Block::Text(words("b")));
    let Block::List { start: None, items } = &items[1].body[1] else {
        panic!("{items:?}")
    };
    assert_eq!(items[0].body, [Block::Text(words("c"))]);
    assert!(matches!(&b[3], Block::List { start: Some(1), items } if items.len() == 1));
    assert_eq!(b[4], Block::Quote(vec![Block::Paragraph(words("quote"))]));
    let (lang, code) = ("rust".into(), "fn main() {}".into());
    assert_eq!(b[5], Block::Code { lang, code });
    assert_eq!(b[6], Block::Rule);
    let Block::Table(table) = &b[7] else {
        panic!("{b:?}")
    };
    assert_eq!(table.header, [words("a"), words("b")]);
    assert_eq!(table.rows, [[words("1"), words("2")]]);
    assert_eq!(b.len(), 8);
}

#[test]
fn unterminated_fence_is_still_code() {
    let b = parse_blocks("```\nlet x = 1;");
    let code = "let x = 1;".into();
    let lang = String::new();
    assert_eq!(b, [Block::Code { lang, code }]);
}

#[test]
fn code_quotes_and_paragraphs_nest_in_lists() {
    let b = parse_blocks("1. Run\n\n   ```sh\n   make\n   ```\n2. Then\n   > - why\n");
    let Block::List { start, items } = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!((*start, items.len()), (Some(1), 2));
    assert_eq!(items[0].body[0], Block::Paragraph(words("Run")));
    assert!(
        matches!(&items[0].body[1], Block::Code { lang, code } if lang == "sh" && code == "make")
    );
    let Block::Quote(inner) = &items[1].body[1] else {
        panic!("{items:?}")
    };
    assert!(matches!(&inner[0], Block::List { start: None, .. }));
}

#[test]
fn inline_spans() {
    assert_eq!(
        line("a **b** *c* `d` ~~e~~ [f](https://x.y) ***g*** snake_case_word"),
        "a *b* _c_ `d` ~e~ [f](https://x.y) *_g_* snake_case_word"
    );
    assert_eq!(
        line("[a **b** `c`](u) _x_"),
        "[a ](u)[*b*](u)[ ](u)[`c`](u) _x_"
    );
    assert_eq!(line("- not a list"), "- not a list");
    assert_eq!(line("# nor a title"), "# nor a title");
    assert_eq!(line("_em_"), "_em_");
    assert_eq!(line(""), "");
    let ink = |src: &str| match &parse_inline(src)[0] {
        Inline::Text(s) => s.marks.ink,
        other => panic!("{other:?}"),
    };
    assert_eq!(ink("**[a](b)**"), Ink::Link);
    assert_eq!(ink("[**a**](b)"), Ink::Primary);
    assert_eq!(ink("***a***"), Ink::Primary);
}

#[test]
fn lone_asterisks_stay_text() {
    assert_eq!(parse_inline("2 * 3 = 6"), words("2 * 3 = 6"));
    assert_eq!(parse_inline("a `b"), words("a `b"));
}

#[test]
fn addresses_entities_and_breaks() {
    assert_eq!(
        line("<https://e.co> and https://e.co/x. &amp; `https://c.d`"),
        "[https://e.co](https://e.co) and [https://e.co/x](https://e.co/x). & `https://c.d`"
    );
    assert_eq!(
        line("[https://a.b](https://c.d)"),
        "[https://a.b](https://c.d)"
    );
    let Block::Paragraph(p) = &parse_blocks("one  \ntwo\nthree\\\nfour")[0] else {
        panic!()
    };
    assert_eq!(show(p), "one⏎two three⏎four");
    assert_eq!(line("\u{1b}[31mred\u{1b}[0m \u{1b}"), "red");
}

#[test]
fn html_tags_draw_and_unknown_ones_leave_their_text() {
    assert_eq!(
        line(
            "<b>x</b> <i>y</i> <kbd>K</kbd> H<sub>2</sub>O <blink>z</blink><script>no</script> a<br>b"
        ),
        "*x* _y_ |K| H2O z a⏎b"
    );
    assert_eq!(
        line("<a href=\"https://e.co\">e</a> <b>open"),
        "[e](https://e.co) *open*"
    );
    let b = parse_blocks(
        "<p align=\"center\">\n  <a href=\"u\"><img src=\"a.png\" width=\"40\" alt=\"A\"></a>\n</p>\n\nafter",
    );
    let Block::Aligned(Align::Center, inner) = &b[0] else {
        panic!("{b:?}")
    };
    let Block::Paragraph(p) = &inner[0] else {
        panic!("{b:?}")
    };
    let Inline::Image(image) = &p[0] else {
        panic!("{b:?}")
    };
    assert_eq!(
        (image.width, image.link.as_deref()),
        (Some(40.0), Some("u"))
    );
    assert_eq!(b[1], Block::Paragraph(words("after")));
    let b = parse_blocks("<details open><summary>More</summary>\n\n- one\n\n</details>\n\nend");
    let Block::Details {
        summary,
        open: true,
        body,
    } = &b[0]
    else {
        panic!("{b:?}")
    };
    assert_eq!(*summary, words("More"));
    assert!(matches!(body[0], Block::List { .. }));
    assert_eq!(b.len(), 2);
    let b = parse_blocks("<table><tr><th>a<th>b</tr><tr><td>1</td><td><b>2</b></td></tr></table>");
    let Block::Table(table) = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(table.header.len(), 2);
    assert_eq!(show(&table.rows[0][1]), "*2*");
}

#[test]
fn tasks_notes_and_callouts() {
    let b = parse_blocks("- [x] done\n- [ ] not\n- plain\n");
    let Block::List { items, .. } = &b[0] else {
        panic!("{b:?}")
    };
    let tasks: Vec<_> = items.iter().map(|i| i.task).collect();
    assert_eq!(tasks, [Some(true), Some(false), None]);
    let b = parse_blocks("A[^n].\n\n[^n]: Why\n");
    let Block::Paragraph(p) = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(show(p), "A^1^.");
    assert!(matches!(&b[1], Block::List { start: Some(1), items } if items.len() == 1));
    let b = parse_blocks("`★ Insight ─────`\nUse `x`\n\n- one\n`─────────`\n\nafter");
    let Block::Callout(inner) = &b[0] else {
        panic!("{b:?}")
    };
    let Block::CalloutHead(head) = &inner[0] else {
        panic!("{inner:?}")
    };
    assert_eq!(show(head), "★ Insight");
    assert!(matches!(&head[0], Inline::Text(s) if s.marks.icon));
    assert!(matches!(inner[1], Block::Paragraph(_)));
    assert!(matches!(inner[2], Block::List { .. }));
    assert_eq!(b[1], Block::Paragraph(words("after")));
}

#[test]
fn list_after_heading_text_does_not_collapse_into_the_paragraph() {
    for text in ["_Commands_\n- one\n- two", "Try this\n1. one\n2. two"] {
        let blocks = parse_blocks(text);
        assert_eq!(blocks.len(), 2);
        assert!(matches!(&blocks[1], Block::List { items, .. } if items.len() == 2));
    }
    assert_eq!(parse_blocks("In the year\n2026. A story.").len(), 1);
}

#[test]
fn markdown_url_scheme_allowlist() {
    assert!(is_safe_markdown_url("https://example.com/a"));
    assert!(is_safe_markdown_url("HTTP://example.com"));
    assert!(is_safe_markdown_url("mailto:user@example.com"));
    assert!(!is_safe_markdown_url("file:///Applications/Calculator.app"));
    assert!(!is_safe_markdown_url("smb://attacker/share/payload"));
    assert!(!is_safe_markdown_url("javascript:alert(1)"));
}

#[test]
fn broken_markup_neither_panics_nor_loses_words() {
    for src in [
        "</div></p></b>a",
        "<div><p>a<div>b</p></div>",
        "<li>a",
        "<td>a</td>",
        "<table>a",
        "| a\n|-\n",
        "<details>a",
        "<ul>a<li>b</ul>",
        "**<b>a**</b>",
        "![a **b**](",
        "- a\n\t- <p>b\n",
        "[^x]",
        "<a href=>a</a>",
        "<h2>a<h3>b",
    ] {
        let b = parse_blocks(src);
        assert!(format!("{b:?}").contains('a'), "{src}: {b:?}");
    }
}

/// Every surface draws every kind of block, in order and without overlap.
#[test]
fn everything_draws_in_order() {
    let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
    let src = "# one\n\ntwo `code`\n\n- three\n  - four\n\n    five\n- [ ] six\n\n> seven\n\n| eight | nine |\n|---|:-:|\n| ten | **eleven** |\n\n`★ Insight ─────`\ntwelve\n`─────────`\n\n<details open><summary>thirteen</summary>\n\nfourteen\n\n</details>\n\n<p align=\"center\">fifteen</p>\n\n1. sixteen\n";
    let blocks = parse_blocks(src);
    for style in [
        Style::chat(&t),
        Style::preview(&t, Surface::Body),
        Style::preview(&t, Surface::Diff),
        Style::plan(&t),
    ] {
        let mut stage = crate::ui::testing::Stage::new(500., 1200.);
        let draw = |ui: &mut Ui| render_blocks(ui, &t, &blocks, &style, "all");
        stage.frame(vec![], Default::default(), draw);
        stage.frame(vec![], Default::default(), draw);
        let mut last = f32::MIN;
        for word in [
            "one",
            "two code",
            "three",
            "four",
            "five",
            "six",
            "seven",
            "EIGHT",
            "ten",
            "★ INSIGHT",
            "twelve",
            "thirteen",
            "fourteen",
            "fifteen",
            "sixteen",
        ] {
            let r = stage.at(word);
            assert!(r.top() > last - 0.5, "{word}");
            assert!(r.right() <= 500., "{word}");
            last = r.bottom() - 6.;
        }
        assert_eq!(stage.at("EIGHT").center().y, stage.at("NINE").center().y);
        assert!(stage.at("four").left() > stage.at("three").left() + 20.);
        assert!((stage.at("fifteen").center().x - 250.).abs() < 1.);
    }
}

#[test]
fn a_summary_opens_and_closes_its_details() {
    let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
    let blocks = parse_blocks("<details><summary>More</summary>\n\nhidden\n\n</details>");
    let style = Style::chat(&t);
    let mut stage = crate::ui::testing::Stage::new(500., 300.);
    let mut draw = |ui: &mut Ui| render_blocks(ui, &t, &blocks, &style, "d");
    stage.frame(vec![], Default::default(), &mut draw);
    assert!(!stage.has("hidden"));
    let at = stage.at("More").center();
    stage.click(at, &mut draw);
    stage.frame(vec![], Default::default(), &mut draw);
    assert!(stage.has("hidden"));
}
