//! The page a Mermaid diagram is drawn in: ours, with the
//! source as data. Mermaid runs at its "strict" level, which cleans markup out
//! of labels; the policy allows our two scripts and no request of any kind.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::Look;

pub const SCRIPT: &str = "mermaid.js";
pub const FONT: &str = "sans.ttf";
/// Longest source drawn, and the largest drawing, in points.
pub(super) const MAX_SOURCE: usize = 100_000;
const MAX_SIDE: f64 = 4000.;

/// What the page says when it is done.
#[derive(Debug, PartialEq)]
pub enum Said {
    Drawn(egui::Vec2),
    Failed(String),
}

/// Mermaid itself: a gzipped file in the app bundle, so it does not count
/// against the binary and takes less disk. A debug build reads it from the
/// kit's packages.
pub fn script_path() -> Option<PathBuf> {
    let bundled = std::env::current_exe().ok().and_then(|exe| {
        let contents = exe.parent()?.parent()?;
        Some(contents.join("Resources/mermaid.min.js.gz"))
    });
    let dev = cfg!(debug_assertions).then(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../kit/node_modules/mermaid/dist/mermaid.min.js")
    });
    bundled.into_iter().chain(dev).find(|p| p.is_file())
}

/// The script's text, inflated if it is the bundled copy.
pub fn script(path: &Path) -> std::io::Result<Vec<u8>> {
    let bytes = std::fs::read(path)?;
    if path.extension().is_none_or(|e| e != "gz") {
        return Ok(bytes);
    }
    let mut text = Vec::new();
    flate2::read::GzDecoder::new(bytes.as_slice()).read_to_end(&mut text)?;
    Ok(text)
}

/// The inflated script, held only while diagrams are being drawn: every
/// drawing is a new page that asks for it, on the main thread.
#[derive(Default)]
pub struct Script(Option<Vec<u8>>);

impl Script {
    /// The text for one page, inflating the file only if it is not held.
    /// Empty (so the page reports a failure) when it cannot be read.
    pub fn serve(&mut self, path: impl FnOnce() -> Option<PathBuf>) -> Vec<u8> {
        if self.0.is_none() {
            self.0 = path().and_then(|p| script(&p).ok());
        }
        self.0.clone().unwrap_or_default()
    }

    /// Nothing is being drawn: give the memory back.
    pub fn forget(&mut self) {
        self.0 = None;
    }
}

/// The page and its policy.
pub fn page(origin: &str, source: &str, look: Look) -> Option<(String, String)> {
    if source.len() > MAX_SOURCE {
        return None;
    }
    // JSON is valid JavaScript; `<` could still end the script element.
    let source = Value::from(source).to_string().replace('<', "\\u003c");
    let (scheme, theme) = if look.dark {
        ("dark", "dark")
    } else {
        ("light", "default")
    };
    let [r, g, b, _] = look.background.to_array();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'unsafe-inline'; font-src {origin}/{FONT}"
    );
    let html = format!(
        r##"<!doctype html><meta charset="utf-8"><style>@font-face{{font-family:Inter;src:url({origin}/{FONT})}}:root{{color-scheme:{scheme}}}html,body{{margin:0;overflow:hidden;background:#{r:02x}{g:02x}{b:02x}}}svg{{display:block}}</style><div id="o"></div><script nonce="{nonce}" src="{origin}/{SCRIPT}"></script><script nonce="{nonce}">
(async () => {{
  const say = (m) => webkit.messageHandlers.ipc.postMessage(JSON.stringify(m));
  try {{
    await document.fonts.load("16px Inter").catch(() => 0);
    mermaid.initialize({{ startOnLoad: false, securityLevel: "strict", theme: "{theme}", fontFamily: "Inter, sans-serif" }});
    const {{ svg }} = await mermaid.render("m", {source});
    const o = document.getElementById("o");
    o.innerHTML = svg;
    const s = o.firstElementChild, v = s.viewBox.baseVal, r = s.getBoundingClientRect();
    const w = Math.ceil((v && v.width) || r.width), h = Math.ceil((v && v.height) || r.height);
    s.style.maxWidth = "none";
    s.setAttribute("width", w);
    s.setAttribute("height", h);
    say({{ drawn: [w, h] }});
  }} catch (e) {{
    say({{ failed: String((e && e.message) || e).slice(0, 2000) }});
  }}
}})();
</script>"##
    );
    Some((html, policy))
}

pub fn read(raw: &str) -> Option<Said> {
    let raw: Value = serde_json::from_str(raw).ok()?;
    if let Some(why) = raw["failed"].as_str() {
        return Some(Said::Failed(why.to_owned()));
    }
    let side = |i: usize| raw["drawn"][i].as_f64().filter(|v| *v >= 1.);
    let (w, h) = (side(0)?, side(1)?);
    // Too large to picture whole: scale it, as a narrow column would.
    let fit = (MAX_SIDE / w.max(h)).min(1.);
    Some(Said::Drawn(egui::vec2((w * fit) as f32, (h * fit) as f32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: Look = Look {
        dark: true,
        background: egui::Color32::from_rgb(1, 2, 255),
    };

    #[test]
    fn the_bundled_script_is_inflated() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        gz.write_all(b"var mermaid;").unwrap();
        let packed = dir.path().join("mermaid.min.js.gz");
        std::fs::write(&packed, gz.finish().unwrap()).unwrap();
        let plain = dir.path().join("mermaid.min.js");
        std::fs::write(&plain, "var mermaid;").unwrap();
        for path in [packed, plain] {
            assert_eq!(script(&path).unwrap(), b"var mermaid;");
        }
    }

    #[test]
    fn the_script_is_read_once_until_it_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mermaid.min.js");
        std::fs::write(&path, "var mermaid;").unwrap();
        let mut held = Script::default();
        assert_eq!(held.serve(|| Some(path.clone())), b"var mermaid;");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(held.serve(|| Some(path.clone())), b"var mermaid;");
        held.forget();
        assert_eq!(held.serve(|| Some(path.clone())), b"");
    }

    #[test]
    fn the_source_stays_data() {
        let source = "graph TD; A[\"</script><script>alert(1)</script>\"]-->B";
        let (html, policy) = page("x://localhost", source, LOOK).unwrap();
        assert_eq!(html.matches("</script>").count(), 2);
        assert!(!html.contains("alert(1)</script>"));
        assert!(html.contains("#0102ff") && html.contains("theme: \"dark\""));
        assert!(policy.starts_with("default-src 'none'; script-src 'nonce-"));
        assert!(!policy.contains("connect-src") && !policy.contains("unsafe-eval"));
        assert!(page("x://localhost", &"a".repeat(MAX_SOURCE + 1), LOOK).is_none());
    }

    #[test]
    fn a_drawing_reports_its_size_or_why_not() {
        let drawn = |raw: &str| read(raw);
        assert_eq!(
            drawn(r#"{"drawn":[120,80.5]}"#),
            Some(Said::Drawn(egui::vec2(120., 80.5)))
        );
        assert_eq!(
            drawn(r#"{"drawn":[8000,2000]}"#),
            Some(Said::Drawn(egui::vec2(4000., 1000.)))
        );
        assert_eq!(
            drawn(r#"{"failed":"Parse error"}"#),
            Some(Said::Failed("Parse error".into()))
        );
        for bad in [r#"{"drawn":[0,10]}"#, r#"{"drawn":["a",1]}"#, "{}", "x"] {
            assert_eq!(drawn(bad), None, "{bad}");
        }
    }
}
