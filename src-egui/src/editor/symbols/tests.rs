use super::*;

/// `line:column name < container` for each symbol.
#[track_caller]
fn check(path: &str, text: &str, want: &[&str]) {
    let mut d = Doc::new("w", path);
    d.load(text);
    let list = d.symbols().into_iter().map(|s| {
        let place = format!("{}:{} {}", s.at.line + 1, s.at.col + 1, s.name);
        if s.within.is_empty() {
            place
        } else {
            format!("{place} < {}", s.within)
        }
    });
    assert_eq!(list.collect::<Vec<_>>(), want, "{path}");
}

#[test]
fn scripts_list_declarations_and_members() {
    check(
        "a.tsx",
        r#"import { a } from 'b'
export default function App({ x = {} }: Props) {
  const local = 1
  const go = useCallback(async () => {
    function inner() {}
  }, [])
  return <div className="class x">function no() const y = 1</div>
}
export const LIMIT: number = 3, other = 4
const pick = (a: string): string => a
const Row = React.memo(function Row() { return null })
interface Props<T> extends Base {
  title: string;
  onPick?(id: number): void
  readonly size: number
}
type Id = string
type Shape = {
  kind: 'a'
}
enum Color { Red, Green = 2 }
abstract class Store extends Base<{}> implements X {
  private count = 0
  static #hidden: number
  @Input() label: string
  constructor(private db: Db) { super() }
  async *load(id: string) {
    const row = await this.db.get(id)
    if (row) { return row }
  }
  get size() { return this.count }
  handle = (e: Event) => { stop(e) }
}
namespace Util { export const deep = 1 }
// function commented() {}
const text = `function no() {}`
x.function = 1
"#,
        &[
            "2:25 App",
            "4:9 go < App",
            "5:14 inner < App",
            "9:14 LIMIT",
            "10:7 pick",
            "11:7 Row",
            "11:33 Row",
            "12:11 Props",
            "13:3 title < Props",
            "14:3 onPick < Props",
            "15:12 size < Props",
            "17:6 Id",
            "18:6 Shape",
            "19:3 kind < Shape",
            "21:6 Color",
            "21:14 Red < Color",
            "21:19 Green < Color",
            "22:16 Store",
            "23:11 count < Store",
            "24:10 #hidden < Store",
            "25:12 label < Store",
            "26:3 constructor < Store",
            "27:10 load < Store",
            "31:7 size < Store",
            "32:3 handle < Store",
            "34:11 Util",
            "34:31 deep < Util",
            "36:7 text",
        ],
    );
}

#[test]
fn json_lists_keys_with_their_path() {
    check(
        "a.json",
        "{\n  // note\n  \"a\": {\"b\": [{\"c\": \"d: e\"}]},\n  \"f\": 1\n}",
        &["3:3 a", "3:9 b < a", "3:16 c < a.b", "4:3 f"],
    );
}

#[test]
fn styles_list_rules_and_variables() {
    check(
        "a.scss",
        "$gap: 4px;\n@media (min-width: 1px) {\n  a:hover,\n  .b { color: red; --x: 1; &:focus { top: 0 } }\n}\n/* .no {} */\n.c#{$d} .e { }\n",
        &[
            "1:1 $gap",
            "2:1 @media (min-width: 1px)",
            "3:3 a:hover, .b < @media (min-width: 1px)",
            "4:20 --x < a:hover, .b",
            "4:28 &:focus < a:hover, .b",
            "7:1 .c#{$d} .e",
        ],
    );
}

#[test]
fn markup_lists_elements_with_id_and_classes() {
    check(
        "a.html",
        "<main id=\"top\">\n<img src=\"x\">\n<p class=\"a b\">text <b>x</b></p>\n<br/>\n</main>\n<footer></footer>",
        &[
            "1:1 main#top",
            "2:1 img < main#top",
            "3:1 p.a.b < main#top",
            "3:21 b < p.a.b",
            "4:1 br < main#top",
            "6:1 footer",
        ],
    );
}

#[test]
fn documents_and_configuration_list_their_parts() {
    check(
        "a.md",
        "# One\n```sh\n# not a heading\n```\n## Two ##\n#tag\n### Three\n## Four\n",
        &[
            "1:1 One",
            "5:1 Two < One",
            "7:1 Three < Two",
            "8:1 Four < One",
        ],
    );
    check(
        "a.yaml",
        "on:\n  push: {a: b}\njobs:\n  # no: 1\n  - name: x\n    run: |\n      key: no\n    \"a b\": http://c\n",
        &[
            "1:1 on",
            "2:3 push < on",
            "3:1 jobs",
            "5:5 name < jobs",
            "6:5 run < jobs",
            "8:5 a b < jobs",
        ],
    );
    check(
        "a.toml",
        "a = 1\n[b.c]\nd = [\n  \"x\",\n]\n[[e]]\n# f = 1\ng.h = \"i = 2\"\n",
        &["1:1 a", "2:1 b.c", "3:1 d < b.c", "6:1 e", "8:1 g.h < e"],
    );
}

#[test]
fn other_languages_list_what_they_declare() {
    check(
        "a.rs",
        "pub(crate) const N: usize = 1;\nconst fn five() {}\nimpl<T> Show for Box<T> where T: X {\n    pub async fn show(&self) {}\n}\nmacro_rules! hey { () => {} }\n// fn no() {}\nlet s = \"fn no()\";\nmod tests {\n    struct A;\n}\n",
        &[
            "1:18 N",
            "2:10 five",
            "3:1 impl<T> Show for Box<T>",
            "4:18 show < impl<T> Show for Box<T>",
            "6:14 hey",
            "9:5 tests",
            "10:12 A < tests",
        ],
    );
    check(
        "a.py",
        "class A(object):\n    async def go(self):\n        return define\n\ndef top(): pass\n",
        &["1:7 A", "2:15 go < A", "5:5 top"],
    );
    check(
        "a.go",
        "type T struct {\n\tn int\n}\nfunc (t *T) Name() string {\n\treturn t.n\n}\nfunc main() {}\nvar x = 1\n",
        &["1:6 T", "4:13 Name", "7:6 main", "8:5 x"],
    );
    check(
        "a.c",
        "#define X(a) (a)\nstruct point {\n  int x;\n};\nstatic int add(int a, int b)\n{\n  return sum(a, b);\n}\nint later(void);\nstruct point *make(int n) {\n  if (n) { go(n); }\n}\n",
        &["2:8 point", "5:12 add", "10:15 make"],
    );
    check(
        "a.java",
        "public final class Main {\n    private List<String> names(int n) {\n        while (next()) {\n        }\n        return build(n);\n    }\n}\n",
        &["1:20 Main", "2:26 names < Main"],
    );
    check(
        "a.sh",
        "go() {\n  echo hi\n}\nfunction stop {\n  :\n}\n",
        &["1:1 go", "4:10 stop"],
    );
    check(
        "a.sql",
        "CREATE TABLE IF NOT EXISTS users (id int);\nselect 1;\ncreate or replace view v as select 1;\n",
        &["1:28 users", "3:24 v"],
    );
    check(
        "a.nix",
        "{\n  services.nginx = {\n    enable = true;\n  };\n}\n",
        &["2:3 services.nginx", "3:5 enable < services.nginx"],
    );
    check("a.txt", "class A {}\n", &[]);
}

#[test]
fn broken_and_large_files_still_have_an_outline() {
    check("a.ts", "function a() {\nconst s = 'open\n", &["1:10 a"]);
    check("a.json", "{\"a\": [\n", &["1:2 a"]);
    let mut d = Doc::new("w", "a.json");
    d.load(&format!("[{}]", "{\"key\": 1},\n".repeat(MOST + 10)));
    assert_eq!(d.symbols().len(), MOST);
}

/// Nothing in the repository's sources trips the scan.
#[test]
fn real_files_are_scanned() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut dirs = vec![
        root.join("src/editor"),
        root.join("../assets/ui/locales/en"),
    ];
    let (mut files, mut symbols) = (0, 0);
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("a folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut d = Doc::new("w", &path.to_string_lossy());
            d.load(&text);
            for s in d.symbols() {
                assert_eq!(d.buf.clamp(s.at), s.at);
                symbols += 1;
            }
            files += 1;
        }
    }
    assert!(files > 20 && symbols > files * 5);
}
