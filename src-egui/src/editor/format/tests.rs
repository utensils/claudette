//! Tests for the formatters: examples, and properties over many made-up and
//! real files.
use super::*;

const TWO: Indent = Indent::Spaces(2);

fn lines(text: &str) -> Vec<String> {
    text.split('\n').map(str::to_owned).collect()
}

fn run(path: &str, text: &str, unit: Indent) -> Result<String, usize> {
    let how = formatter(Lang::from_path(path), path).expect("a formatter");
    format(&lines(text), how, unit).map(|l| l.join("\n"))
}

#[track_caller]
fn check(path: &str, text: &str, want: &str) {
    let got = run(path, text, TWO).expect("balanced");
    assert_eq!(got, want, "{path}");
    assert_eq!(run(path, &got, TWO).as_deref(), Ok(want), "twice, {path}");
}

#[test]
fn json_is_laid_out_and_keeps_order_numbers_and_comments() {
    check(
        "a.json",
        "{\"b\":1.0e+05,\"a\":[1,2,{}],// why\n\"c\":[ ],/* x */\"d\":{\"e\":\"a  :{\"}\n// end\n}\n",
        r#"{
  "b": 1.0e+05,
  "a": [
    1,
    2,
    {}
  ], // why
  "c": [], /* x */
  "d": {
    "e": "a  :{"
  }
  // end
}
"#,
    );
    check("a.jsonc", "[1,2,]", "[\n  1,\n  2,\n]");
    check("a.json5", "{a:'x y',}", "{\n  a: 'x y',\n}");
    check("a.json", "", "");
    // Missing commas are for the author to add.
    check("a.json", "[1 2\n3]", "[\n  1 2\n  3\n]");
    let tabs = run("a.json", "[[1]]", Indent::Tabs);
    assert_eq!(tabs.as_deref(), Ok("[\n\t[\n\t\t1\n\t]\n]"));
}

#[test]
fn styles_indent_by_block_and_tell_selectors_from_values() {
    check(
        "a.scss",
        "@use 'x';\n  a,\nb > c {\ncolor:red;   \n    transition: opacity 1s,\ntransform 1s;\n/* keep\n      this */\n&:hover, &:focus\n{\nwidth: calc(\n1px + #{$b}\n);\n}\n// last  \n}\n$m: (\na: 1,\nb: (c: 2),\n);\n",
        "@use 'x';\na,\nb > c {\n  color:red;\n  transition: opacity 1s,\n    transform 1s;\n  /* keep\n      this */\n  &:hover, &:focus\n  {\n    width: calc(\n      1px + #{$b}\n    );\n  }\n  // last  \n}\n$m: (\n  a: 1,\n  b: (c: 2),\n);\n",
    );
    check(
        "a.css",
        "@media print,\n(min-width: 1px) {\na::before { content: \"}\";\n}\n}",
        "@media print,\n  (min-width: 1px) {\n  a::before { content: \"}\";\n  }\n}",
    );
}

#[test]
fn scripts_indent_by_bracket_and_statement() {
    check(
        "a.ts",
        r#"
export function f(
a: string,
      b = {
c: 1,
},
): void {
if (a &&
b) {
return
}
for (const x of y)
g(x)
if (a)
if (b)
c()
else
d()
const p = q
.then((r) => {
return r
})
.catch(() => {})
i++
switch (a) {
// first
case 1:
x()
// inner
break
default: {
y()
}
}
do {
z()
} while (a)
type T =
| 'a'
| 'b'
const one = 1,
two = 2
class A extends B
implements C {
d = 1
}
const m: Map<
string,
Array<number>
> = new Map()
}
"#,
        r#"
export function f(
  a: string,
  b = {
    c: 1,
  },
): void {
  if (a &&
    b) {
    return
  }
  for (const x of y)
    g(x)
  if (a)
    if (b)
      c()
    else
      d()
  const p = q
    .then((r) => {
      return r
    })
    .catch(() => {})
  i++
  switch (a) {
    // first
    case 1:
      x()
      // inner
      break
    default: {
      y()
    }
  }
  do {
    z()
  } while (a)
  type T =
    | 'a'
    | 'b'
  const one = 1,
    two = 2
  class A extends B
    implements C {
    d = 1
  }
  const m: Map<
    string,
    Array<number>
  > = new Map()
}
"#,
    );
}

#[test]
fn literals_and_comments_are_never_touched() {
    let text = "{\nconst a = `  x {\n      ${f(`\n  in {  \n`)}  \n    `;   \nconst r = /[/'\"`{(]+/g; /*  {\n   (  \n  */ b();\nconst s = 'a\\\n   b  ';\nif (x) /'/.test(y)\n}";
    check(
        "a.ts",
        text,
        "{\n  const a = `  x {\n      ${f(`\n  in {  \n`)}  \n    `;\n  const r = /[/'\"`{(]+/g; /*  {\n   (  \n  */ b();\n  const s = 'a\\\n   b  ';\n  if (x) /'/.test(y)\n}",
    );
}

#[test]
fn jsx_indents_by_element() {
    check(
        "a.tsx",
        "const A = <T,>(p: T) => (\n<div\nclassName=\"a\n  b\"\nonClick={() => {\ngo()\n}}\n>\nDon't {name}'s (:\n<B a={1} />\n{ok && (\n<i>x</i>\n)}\n<>\n<C.D/>\n</>\n</div>\n)\nconst n = a < b && c > d\nf<X>()\n",
        "const A = <T,>(p: T) => (\n  <div\n    className=\"a\n  b\"\n    onClick={() => {\n      go()\n    }}\n  >\n    Don't {name}'s (:\n    <B a={1} />\n    {ok && (\n      <i>x</i>\n    )}\n    <>\n      <C.D/>\n    </>\n  </div>\n)\nconst n = a < b && c > d\nf<X>()\n",
    );
}

#[test]
fn markup_indents_by_element_and_leaves_raw_text() {
    check(
        "a.html",
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"x\">\n<script>\n   if (a < b) {  \n</script>\n</head>\n<body>\n<ul>\n<li>one\n<li>two <a href=\"#\">long\nlink</a>\n</ul>\n<img\nsrc=\"a\"\nalt=\"b\n c\">\n<pre>\n  a  \n b</pre>\n<textarea>\n x\n  </textarea>\n<!-- <div>\n    -->\n<br/>text   \n</body>\n</html>\n",
        "<!DOCTYPE html>\n<html>\n<head>\n  <meta charset=\"x\">\n  <script>\n   if (a < b) {  \n</script>\n</head>\n<body>\n  <ul>\n    <li>one\n    <li>two <a href=\"#\">long\n      link</a>\n  </ul>\n  <img\n    src=\"a\"\n    alt=\"b\n c\">\n  <pre>\n  a  \n b</pre>\n  <textarea>\n x\n  </textarea>\n  <!-- <div>\n    -->\n  <br/>text\n</body>\n</html>\n",
    );
    // Indented under <html>, it stays so.
    check(
        "a.html",
        "<html>\n    <body>\n<p>x\n    </body>\n</html>",
        "<html>\n  <body>\n    <p>x\n  </body>\n</html>",
    );
}

#[test]
fn unbalanced_text_is_refused_with_its_line() {
    for (path, text, line) in [
        ("a.json", "{\n[1}\n}", 2),
        ("a.json", "[\n\"a\n]", 2),
        ("a.css", "a {\nb {\n}", 1),
        ("a.css", "a {\ncontent: \"x;\n}", 2),
        ("a.css", "a {}\n/* x", 2),
        ("a.ts", "f(\n)\n}", 3),
        ("a.ts", "x = `\n${a\n", 1),
        ("a.tsx", "x = <a>\n</b>", 2),
        ("a.html", "<div>\n<p>\n</span></div>", 3),
        ("a.html", "<div>\n<b>", 2),
    ] {
        assert_eq!(run(path, text, TWO), Err(line), "{text}");
    }
}

#[test]
fn only_what_can_be_formatted_has_a_formatter() {
    for path in [
        "a.jsonl", "a.ndjson", "a.sass", "a.vue", "a.svelte", "a.rs", "a.xml", "a",
    ] {
        assert!(formatter(Lang::from_path(path), path).is_none(), "{path}");
    }
}

/// Pieces of each language that are whole by themselves, and brackets to
/// put them in. `~` is where space may go.
struct Grammar {
    path: &'static str,
    pieces: &'static [&'static str],
    wraps: &'static [(&'static str, &'static str)],
    between: &'static str,
}

const GRAMMARS: &[Grammar] = &[
    Grammar {
        path: "a.jsonc",
        pieces: &[
            "1.50",
            "-0e+9",
            "\"a  b\"",
            "\"{\\\"[\"",
            "null",
            "/* a\n  b */~1",
            "// c  \n~true",
            "{}",
            "[~]",
            "{~// x\n}",
            "\"é 🦀\"",
        ],
        wraps: &[
            ("[~", "~]"),
            ("{~\"k\"~:~", "~}"),
            ("{\"a\":1~,~\"b\":~", "~// z\n~}"),
        ],
        between: "~,~",
    },
    Grammar {
        path: "a.ts",
        pieces: &[
            "a()~",
            "x = 1~;",
            "const a = 1,~b = 2~;",
            "return `  {\n ${b ? `\n  )` : 1}  \n`",
            ";/[{(/]/g.test(a)~;",
            "// {  \n",
            "/* (\n   x  \n */",
            "if (a)~b()~else~c()~;",
            "for (;;)~x()~;",
            "a~.b()~.c()~;",
            "a~? b~: c~;",
            "'it\\'s {'~;",
            "x~+~y~;",
            "case_(1)~;",
            "type T =~| 'a'~| 'b'~;",
            "f<~A,~B<C>~>()~;",
            "i++~",
            "@dec()~class A {}~",
            "do~x()~;while (a)~;",
            "é = '🦀  '~;",
            "a = b~as~C~;",
            "...x~,",
            "!a~",
        ],
        wraps: &[
            ("f(~", "~)~;"),
            ("{~", "~}~"),
            ("if (a~&& b)~{~", "~}~else~{~}~"),
            ("switch (a)~{~case 1:~", "~default:~b()~}~"),
            ("x = [~", "~]~;"),
            ("g((a) =>~{~", "~},~1)~;"),
            ("class A~extends B~{~m()~{~", "~}~p = 1~}~"),
            ("while (x)~{~", "~}~"),
        ],
        between: "\n~",
    },
    Grammar {
        path: "a.tsx",
        pieces: &[
            "text it's (~",
            "<b/>~",
            "{a}~",
            "<i>x~y</i>~",
            "{/* { */}~",
            "{a~? <b/>~: <i/>}~",
            "<A~b=\"c\n  d\"~e={{ f:~1 }}~/>~",
            "&nbsp;;~",
        ],
        wraps: &[
            ("<div>~", "~</div>~"),
            ("<>~", "~</>~"),
            ("<A.B~c={1}~>~", "~</A.B>~"),
            ("{a &&~(~<p>~", "~</p>~)~}~"),
            ("{l.map((x) =>~{~return~<li>~", "~</li>~})}~"),
        ],
        between: "\n~",
    },
    Grammar {
        path: "a.scss",
        pieces: &[
            "color:~red~;",
            "a~:~b,~c~;",
            "// it's {  \n",
            "/* {\n  x  \n */",
            "content: \"}  \"~;",
            "background: url(a;b.png)~;",
            "$m: (~a: 1,~b: 2~)~;",
            "@include x(~$a,~$b~)~;",
            "--x:~#{$y}~;",
            "width: calc(~1px~+ 2px~)~;",
        ],
        wraps: &[
            ("a,~b~{~", "~}~"),
            ("@media (a)~and (b)~{~", "~}~"),
            (".a#{$b}~> c~{~", "~}~"),
            ("&:hover~{~", "~}~"),
        ],
        between: "\n~",
    },
    Grammar {
        path: "a.html",
        pieces: &[
            "text~",
            "<br>~",
            "<img~src=\"a\n  b\"~alt=x~>~",
            "<!-- <a>\n   -->~",
            "<b>x~y</b>~",
            "<script>\n   if (a<b) {  \n  </script>~",
            "<pre>  \n a </pre>~",
            "a & b < c~",
            "<p>one~<p>two~",
            "<textarea>\n\n  </textarea>~",
            "<input~disabled~/>~",
        ],
        wraps: &[
            ("<div>~", "~</div>~"),
            ("<ul>~<li>~", "~<li>~x~</ul>~"),
            ("<DIV~class='a'~>~", "~</div>~"),
            ("<table>~<tr>~<td>~", "~</table>~"),
            ("<a~href='>'~>~", "~</a>~"),
        ],
        between: "~",
    },
];

struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn space(&mut self, out: &mut String, text: &str) {
        const SPACE: &[&str] = &[
            " ", " ", "\n", "\n  ", "\n      ", "\n\t", "  \n", "\n\n   ", "\t", "\n   \n ",
        ];
        for (i, part) in text.split('~').enumerate() {
            if i > 0 {
                out.push_str(SPACE[self.roll(SPACE.len())]);
            }
            out.push_str(part);
        }
    }

    fn write(&mut self, g: &Grammar, out: &mut String, depth: usize) {
        for i in 0..1 + self.roll(3) {
            if i > 0 {
                self.space(out, g.between);
            }
            if depth > 0 && self.roll(2) == 0 {
                let (open, close) = g.wraps[self.roll(g.wraps.len())];
                self.space(out, open);
                self.write(g, out, depth - 1);
                self.space(out, close);
            } else {
                let piece = g.pieces[self.roll(g.pieces.len())];
                self.space(out, piece);
            }
        }
    }
}

/// The text of every token, so a string or comment that changed shows.
fn pieces(path: &str, text: &str) -> Vec<String> {
    let cut = |s: usize, e: usize| text[s..e].to_owned();
    match formatter(Lang::from_path(path), path) {
        Some(Formatter::Json) => {
            let t = json::tokens(text);
            t.iter().map(|t| cut(t.start, t.end)).collect()
        }
        Some(Formatter::Style) => {
            let t = style::tokens(&lines(text), text).0;
            t.iter().map(|t| cut(t.start, t.end)).collect()
        }
        Some(Formatter::Script { jsx }) => {
            let t = script::lex(text, jsx).0;
            t.iter().map(|t| cut(t.start, t.end)).collect()
        }
        _ => {
            let t = markup::lex(text).0;
            t.iter().map(|t| cut(t.start, t.end)).collect()
        }
    }
}

#[track_caller]
fn properties(path: &str, text: &str, unit: Indent) {
    let once = match run(path, text, unit) {
        Ok(once) => once,
        Err(line) => panic!("line {line} of {path} is not balanced:\n{text}"),
    };
    let solid = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    assert_eq!(solid(text), solid(&once), "{path}:\n{text}");
    assert_eq!(pieces(path, text), pieces(path, &once), "{path}:\n{text}");
    let twice = run(path, &once, unit);
    assert_eq!(
        twice.as_deref(),
        Ok(once.as_str()),
        "twice, {path}:\n{text}"
    );
}

#[test]
fn made_up_files_keep_their_text_and_settle_at_once() {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    for g in GRAMMARS {
        for n in 0..1500 {
            let mut text = String::new();
            if g.path == "a.tsx" {
                text.push_str("const a = (\n<main>\n");
            }
            if n % 7 == 0 {
                dice.space(&mut text, "~");
            }
            dice.write(g, &mut text, 1 + n % 4);
            if g.path == "a.tsx" {
                text.push_str("\n</main>\n)\n");
            }
            let unit = [TWO, Indent::Spaces(4), Indent::Tabs, Indent::Spaces(3)][n % 4];
            properties(g.path, &text, unit);
        }
    }
}

/// The repository's own sources: nothing in them is unbalanced.
#[test]
fn real_files_keep_their_text_and_settle_at_once() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut dirs: Vec<_> = ["assets/ui", "kit/src", "src/ui-mobile/src"]
        .iter()
        .map(|d| root.join(d))
        .collect();
    let mut seen = 0;
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let name = path.to_string_lossy().into_owned();
            if formatter(Lang::from_path(&name), &name).is_none() {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .expect("text")
                .replace("\r\n", "\n");
            if text.len() > 400_000 {
                continue;
            }
            properties(&name, &text, TWO);
            seen += 1;
            if let Ok(out) = std::env::var("FORMAT_DUMP") {
                let to = std::path::Path::new(&out).join(name.replace('/', "%"));
                std::fs::write(to, run(&name, &text, TWO).unwrap()).unwrap();
            }
        }
    }
    assert!(seen > 20, "{seen} files");
}

fn doc(path: &str, text: &str) -> Doc {
    let mut d = Doc::new("w", path);
    d.load(text);
    d
}

#[test]
fn formatting_is_one_undo_step_and_keeps_the_cursor() {
    let mut d = doc("a.ts", "f(() => {\n      go(1)\n\n})   \n");
    d.move_to(Pos::new(1, 8), false);
    assert_eq!(d.format(), Ok(()));
    let unit = " ".repeat(d.indentation.width());
    assert_eq!(d.text(), format!("f(() => {{\n{unit}go(1)\n\n}})\n"));
    assert_eq!(d.sel.head, Pos::new(1, unit.len() + 2));
    assert!(d.is_dirty());
    // Nothing left to do: no step of its own.
    let version = d.version;
    assert_eq!(d.format(), Ok(()));
    assert_eq!(d.version, version);
    d.undo();
    assert_eq!(d.text(), "f(() => {\n      go(1)\n\n})   \n");
    assert_eq!(d.sel.head, Pos::new(1, 8));
    assert!(!d.is_dirty(), "back to the saved text");
    assert!(!d.history.can_undo());
    d.redo();
    assert!(d.is_dirty());
}

#[test]
fn cursors_follow_their_text_when_lines_change() {
    let mut d = doc("a.json", "{\"key\": [1, 22, \"a b\"]}");
    let at = |c| Selection::caret(Pos::new(0, c));
    d.select_many(vec![at(13), at(0), at(20), at(24)]);
    d.format().unwrap();
    assert_eq!(d.buf.line(3), "        22,");
    assert_eq!(d.buf.line(4), "        \"a b\"");
    let heads: Vec<Pos> = d.all().iter().map(|s| s.head).collect();
    let want = [(3, 9), (0, 0), (4, 12), (6, 1)].map(|(l, c)| Pos::new(l, c));
    assert_eq!(heads, want);
    d.undo();
    assert_eq!(d.text(), "{\"key\": [1, 22, \"a b\"]}");
}

#[test]
fn refusals_leave_the_document_clean() {
    let mut d = doc("a.json", "{\n[}");
    assert_eq!(d.format(), Err(Refusal::Unbalanced(2)));
    assert!(!d.is_dirty() && !d.history.can_undo());
    let mut d = doc("a.rs", "fn  a() {}");
    assert_eq!(d.format(), Err(Refusal::Unsupported));
    // Mixed line breaks stay mixed.
    let mut d = doc("a.css", "a {\r\nb: c;  \r\n}\n");
    d.format().unwrap();
    let unit = " ".repeat(d.indentation.width());
    assert_eq!(d.text(), format!("a {{\r\n{unit}b: c;\r\n}}\n"));
}
