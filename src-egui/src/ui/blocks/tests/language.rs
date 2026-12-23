//! The blocks in another language: no English caption is left on a drawn
//! block, and none is written into the code that draws them.

use std::collections::BTreeSet;
use std::path::Path;

use super::*;
use crate::i18n;
use crate::i18n::source::{holds, literals, open};
use crate::ui::blocks::{frame, loader::Load};

/// Switches the language for a test and puts English back, also on a panic.
struct Language;

impl Language {
    fn set(code: &str) -> Self {
        i18n::set_language(code);
        Self
    }
}

impl Drop for Language {
    fn drop(&mut self) {
        i18n::set_language("en");
    }
}

/// Every key of a block caption with its English and French text.
fn captions() -> Vec<(&'static str, &'static str, &'static str)> {
    let _back = Language::set("en");
    let keys: Vec<_> = i18n::keys("chat")
        .into_iter()
        .filter(|k| k.starts_with("rich_"))
        .collect();
    let all = |code| {
        i18n::set_language(code);
        keys.iter().map(|k| i18n::t("chat", k)).collect::<Vec<_>>()
    };
    let (en, fr) = (all("en"), all("fr"));
    assert!(keys.len() > 90, "only {} captions", keys.len());
    keys.iter()
        .zip(en)
        .zip(fr)
        .map(|((k, en), fr)| (*k, en, fr))
        .collect()
}

/// The text around a template's placeholders.
fn fragments(template: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once("{{") {
        out.push(before);
        rest = after.split_once("}}").map_or("", |(_, r)| r);
    }
    out.push(rest);
    out
}

/// Whether `text` is `template` with its placeholders filled in.
fn fits(template: &str, text: &str) -> bool {
    let parts = fragments(template);
    let (first, rest) = parts.split_first().expect("a template has a first part");
    let Some(mut text) = text.strip_prefix(first) else {
        return false;
    };
    let Some((last, middle)) = rest.split_last() else {
        return text.is_empty();
    };
    for part in middle {
        let Some((_, after)) = text.split_once(part) else {
            return false;
        };
        text = after;
    }
    text.ends_with(last)
}

fn shape_texts(shape: &egui::Shape, out: &mut BTreeSet<String>) {
    match shape {
        egui::Shape::Vec(v) => v.iter().for_each(|s| shape_texts(s, out)),
        egui::Shape::Text(t) => {
            let text = t.galley.text();
            out.insert(text.to_string());
            // A callout is one paragraph of several texts.
            for s in &t.galley.job.sections {
                out.insert(text[s.byte_range.start.0..s.byte_range.end.0].to_string());
            }
            out.insert(text.trim_start_matches("· ").to_string());
        }
        _ => {}
    }
}

/// Draw a frame and collect what it shows and what a screen reader hears.
/// `click` presses the text that reads so.
fn read(
    h: &mut Harness,
    click: Option<&str>,
    seen: &mut BTreeSet<String>,
    mut draw: impl FnMut(&mut egui::Ui, &ThemeTokens),
) {
    let t = h.tokens.clone();
    let mut run = |events: Vec<egui::Event>| {
        h.time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 20_000.0))),
            time: Some(h.time),
            events,
            ..Default::default()
        };
        let mut out = h.ctx.run_ui(input, |ui| draw(ui, &t));
        out.textures_delta.clear();
        out
    };
    let mut out = run(Vec::new());
    if let Some(label) = click {
        let at = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("nothing reads {label:?}"));
        for pressed in [true, false] {
            run(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
        out = run(vec![egui::Event::PointerGone]);
    }
    for s in &out.shapes {
        shape_texts(&s.shape, seen);
    }
    for (_, n) in out.platform_output.accesskit_update.unwrap().nodes {
        // A label's text is its value. Longer names join two captions.
        for name in [n.label(), n.value()].into_iter().flatten() {
            seen.insert(name.to_string());
            seen.extend(name.split(". ").map(str::to_string));
            seen.extend(name.split(", ").map(str::to_string));
        }
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = claudette::process::std_command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// A worktree whose HEAD changed one pinned file and removed another.
fn worktree(dir: &Path) -> String {
    let put = |name: &str, body: &str| std::fs::write(dir.join(name), body).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    for name in ["same.rs", "changed.rs", "gone.rs"] {
        put(name, "un\ndeux\ntrois\n");
    }
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "un"]);
    let pinned = claudette::process::std_command("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .unwrap();
    put("changed.rs", "un\n2\ntrois\n");
    std::fs::remove_file(dir.join("gone.rs")).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "deux"]);

    put("a.txt", "un");
    put("b.txt", "deux");
    std::fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
    std::fs::write(dir.join("shot.png"), png_bytes(4, 4)).unwrap();
    put("vide.csv", "n,d\n");
    // Over both the row and the byte cap.
    let row = format!("x,{}\n", "9".repeat(400));
    put(
        "grand.csv",
        &format!(
            "n,d\n{}",
            row.repeat(loader::MAX_TEXT_BYTES as usize / row.len() + 10)
        ),
    );
    let sha = String::from_utf8(pinned.stdout).unwrap();
    sha.trim().to_string()
}

/// Captions this test does not have to reach: tooltips, which need a resting pointer,
/// and keys only the old app's document host used.
const NOT_DRAWN: [&str; 11] = [
    "rich_block_choose_named",
    "rich_block_code_region",
    "rich_block_copied",
    "rich_block_decision_accept_hint",
    "rich_block_hide_source",
    "rich_status_done",
    "rich_status_failed",
    "rich_status_needs_you",
    "rich_status_queued",
    "rich_status_running",
    "rich_status_skipped",
];

#[test]
fn no_english_caption_is_left_on_a_block_in_french() {
    let captions = captions();
    let dir = tempfile::tempdir().unwrap();
    let sha = worktree(dir.path());
    let _back = Language::set("fr");
    let mut h = Harness::new();
    h.ctx.enable_accesskit();

    let code = |path: &str| format!(r#"{{"path":"{path}","lines":[1,3],"commit":"{sha}"}}"#);
    let csv = |path: &str| {
        format!(r#"{{"columns":[{{"key":"n"}},{{"key":"d"}}],"source":"{path}","limit":2}}"#)
    };
    let mut blocks: Vec<(&str, String)> =
        SAMPLES.iter().map(|(k, s)| (*k, s.to_string())).collect();
    for kind in ["ask", "note", "caveat"] {
        blocks.push(("callout", format!(r#"{{"kind":"{kind}","text":"x"}}"#)));
    }
    blocks.extend([
        ("metrics", r#"[{"label":"x","value":1}]"#.into()),
        ("chart", SAMPLES[1].1.replace("bar", "line")),
        (
            "plan",
            r#"{"caption":"x","unit":"day","steps":[{"name":"y","start":0,"days":7}]}"#.into(),
        ),
        (
            "table",
            r#"{"columns":[{"key":"n"}],"rows":[{"n":2},{"n":1}],"sort":{"key":"n","dir":"asc"}}"#
                .into(),
        ),
        ("table", csv("vide.csv")),
        ("table", csv("grand.csv")),
        ("table", csv("bin.dat")),
        (
            "compare",
            r#"{"before":"shot.png","after":"shot.png","mode":"slider"}"#.into(),
        ),
        (
            "compare",
            r#"{"before":"absent.txt","after":"a.txt"}"#.into(),
        ),
        ("code", code("same.rs")),
        ("code", code("changed.rs")),
        ("code", code("gone.rs")),
        ("code", code("never.rs")),
    ]);

    let worktree_host = BlockHost {
        worktree: Some(dir.path().to_path_buf()),
        ..host()
    };
    let mut seen = BTreeSet::new();
    let draw = |ui: &mut egui::Ui, t: &ThemeTokens, host: &BlockHost| {
        with_host(&ui.ctx().clone(), host.clone(), || {
            for (i, (lang, src)) in blocks.iter().enumerate() {
                assert!(fence(ui, t, lang, src, i), "{lang} {src}");
            }
        });
    };
    // No workspace, then reading one, then all of it read.
    read(&mut h, None, &mut seen, |ui, t| draw(ui, t, &host()));
    read(&mut h, None, &mut seen, |ui, t| draw(ui, t, &worktree_host));
    for _ in 0..1000 {
        let mut now = BTreeSet::new();
        read(&mut h, None, &mut now, |ui, t| draw(ui, t, &worktree_host));
        let loading = now.iter().any(|s| s.starts_with("Lecture de "));
        seen.extend(now);
        if !loading {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for label in ["Tout afficher", "voir la version actuelle"] {
        read(&mut h, Some(label), &mut seen, |ui, t| {
            draw(ui, t, &worktree_host)
        });
    }
    // Being written, broken, and in a document without its files.
    let html = r##"<cd-code data='{"path":"a.rs","lines":[1,2]}'></cd-code>
        <cd-annotate data='{"image":"x.png","pins":[{"x":1,"y":2,"text":"y"}]}'></cd-annotate>
        <cd-table></cd-table><cd-table src="x"></cd-table><cd-table src="#x"></cd-table>"##;
    let document = claudette::documents::blocks::extract(html);
    let resources = json!({"images": {"x.png": "data:image/png,x"}});
    for _ in 0..200 {
        read(&mut h, None, &mut seen, |ui, t| {
            for (i, kind) in BlockKind::ALL.into_iter().enumerate() {
                frame::skeleton(ui, t, kind);
                let source = frame::Source {
                    lang: "json",
                    text: "{}",
                };
                frame::error_frame(ui, t, kind, "x", source, egui::Id::unique(("e", i)));
            }
            for (i, b) in document.blocks.iter().enumerate() {
                document_block(ui, t, b, Some(&resources), i);
            }
        });
        if seen.iter().any(|s| s.contains("comme image")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let mut wrong = Vec::new();
    for (key, en, fr) in captions {
        if en != fr
            && let Some(s) = seen.iter().find(|s| fits(en, s))
        {
            wrong.push(format!("{key} is English: {s:?}"));
        }
        if !NOT_DRAWN.contains(&key) && !seen.iter().any(|s| fits(fr, s)) {
            wrong.push(format!("{key} was not drawn: {fr:?}"));
        }
    }
    for day in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] {
        // The sample chart names its own days.
        if !SAMPLES[1].1.contains(day) && seen.contains(day) {
            wrong.push(format!("{day} is English"));
        }
    }
    assert!(seen.contains("sam."), "the plan names its days in French");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_kept_read_error_is_worded_in_the_language_it_is_drawn_in() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let error = || match loader::workspace_image(&ctx, dir.path(), "x.png") {
        Load::Error(e) => Some(e),
        _ => None,
    };
    let _back = Language::set("en");
    let en = (0..500)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            error()
        })
        .expect("the read fails");
    assert!(en.starts_with("Couldn't read x.png: "), "{en}");
    i18n::set_language("fr");
    // From the cache: a new read would say it is loading.
    let fr = error().expect("the error was kept");
    assert!(fr.starts_with("Impossible de lire x.png : "), "{fr}");
}

#[test]
fn each_kind_and_state_has_its_own_caption_in_every_language() {
    let _back = Language::set("en");
    for code in i18n::SUPPORTED {
        i18n::set_language(code);
        let word = |key: String| i18n::try_t("chat", &key).expect("a caption");
        for kind in BlockKind::ALL {
            let name = kind.name();
            assert_eq!(
                frame::failed_caption(kind),
                word(format!("rich_block_failed_{name}"))
            );
            assert_eq!(
                frame::drawing_caption(kind),
                word(format!("rich_block_drawing_{name}"))
            );
        }
        for (state, key) in [
            ("done", "done"),
            ("failed", "failed"),
            ("running", "running"),
            ("queued", "queued"),
            ("needs-you", "needs_you"),
            ("skipped", "skipped"),
        ] {
            let label = StatusCanon::of(state).unwrap().label();
            assert_eq!(label, word(format!("rich_status_{key}")));
        }
        let days = i18n::t("common", "date_weekdays");
        assert_eq!(days.split('|').count(), 7, "{code}: {days}");
    }
}

/// Reads like a caption: a capitalised word, or a word next to a space.
fn prose(s: &str) -> bool {
    let b = s.as_bytes();
    let lower = |i: usize| b.get(i).is_some_and(u8::is_ascii_lowercase);
    (0..b.len()).any(|i| {
        (b[i].is_ascii_uppercase() && lower(i + 1))
            || (b[i] == b' '
                && ((lower(i + 1) && lower(i + 2)) || (i >= 2 && lower(i - 1) && lower(i - 2))))
    })
}

/// English in the block code that is not a caption: words of the JSON, numbers,
/// and the detail of a failed read, which the old app did not translate either.
const NOT_CAPTIONS: [&str; 23] = [
    "Mon",
    "Tue",
    "Wed",
    "Thu",
    "Fri",
    "Sat",
    "Sun",
    "NaN",
    "Infinity",
    "-Infinity",
    "Picture({}x{})",
    "public parse API, used by tests and the document pane",
    "{rel} leaves the workspace",
    "{path} is not a regular file",
    "{path} is too large to draw",
    "not a PNG image",
    "unsupported PNG colour type",
    "truncated PNG frame",
    "image too large",
    "image dimensions overflow",
    "image dimensions {}×{} exceed maximum allowed pixel budget",
    "image size overflow",
    "decoded image exceeds memory budget",
];

/// Covers `src/ui/blocks` only; the listed places elsewhere are checked by
/// `i18n::tests::translated_places_keep_reading_their_key`.
#[test]
fn block_code_spells_out_no_caption() {
    let captions = captions();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/blocks");
    let mut found = Vec::new();
    let mut allowed = BTreeSet::new();
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".rs") || name == "tests.rs" {
            continue;
        }
        files += 1;
        // Schema errors name JSON fields and are English, as in the core.
        let parses = ["parse.rs", "table_data.rs", "json_repair.rs"].contains(&name.as_str());
        for s in literals(&std::fs::read_to_string(&path).unwrap()) {
            let opened = open(&s);
            let copied = captions
                .iter()
                .find(|(_, en, _)| holds(&opened, &open(en)))
                .map(|(k, ..)| *k);
            if copied.is_none() && NOT_CAPTIONS.contains(&s.as_str()) {
                allowed.insert(s);
            } else if copied.is_some() || (!parses && prose(&s)) {
                found.push(format!("{name}: {s:?} ({copied:?})"));
            }
        }
    }
    assert!(files > 10, "read {files} files");
    assert!(found.is_empty(), "use word!(..): {found:#?}");
    assert_eq!(
        allowed.len(),
        NOT_CAPTIONS.len(),
        "still in use: {allowed:?}"
    );

    assert!(prose("Compare") && prose("from {s}") && prose("· lines {a}") && prose("+{i} wk"));
    assert!(!prose("file-sheet") && !prose("rich_block_copy"));
}
