//! In-memory equivalent of debug_put_document. Keep probes separate from the
//! library, history, worktrees and all document actions.
use crate::theme::ThemeTokens;
use crate::ui::markdown;
use crate::views::documents::{html_preview::Preview, pane};
use egui::{Context, Id, vec2};
use serde_json::Value;
use std::collections::HashMap;

type Key = (String, u32);

#[derive(Default, Debug)]
pub struct Probes {
    pages: HashMap<Key, Preview>,
    visible: Option<Key>,
}

fn key(p: &Value) -> Result<Key, String> {
    let id = p
        .get("document_id")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty() && v.len() <= 128 && !v.contains(char::is_control))
        .ok_or("expected document_id")?;
    let version = p
        .get("version")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or("expected an unsigned 32-bit version")?;
    Ok((id.to_owned(), version))
}

impl Probes {
    pub fn put(&mut self, p: &Value) -> Result<(), String> {
        let k = key(p)?;
        let html = p
            .get("html")
            .and_then(Value::as_str)
            .ok_or("expected html")?;
        if html.len() > 512 * 1024 {
            return Err("document probe exceeds 512 KiB".into());
        }
        if self.pages.len() >= 8 && !self.pages.contains_key(&k) {
            return Err("clear_document_probes before adding more versions".into());
        }
        self.pages.insert(k, Preview::parse(html));
        Ok(())
    }

    pub fn open(&mut self, p: &Value) -> Result<(), String> {
        let k = key(p)?;
        if !self.pages.contains_key(&k) {
            return Err("no matching document probe".into());
        }
        self.visible = Some(k);
        Ok(())
    }

    pub fn show(&mut self, ctx: &Context, t: &ThemeTokens) {
        let Some(k) = self.visible.as_ref() else {
            return;
        };
        let Some(p) = self.pages.get(k) else { return };
        let mut open = true;
        let bounds = crate::views::devtools::bounds(ctx);
        let max = (bounds.size() - vec2(12., 12.)).max(vec2(130., 90.));
        egui::Window::new(format!("Document preview  ·  {}  v{}", k.0, k.1))
            .id(Id::unique("document-probe-window"))
            .constrain_to(bounds)
            .default_pos(bounds.center() - vec2(340., 330.).min(max * 0.5))
            .open(&mut open)
            .collapsible(false)
            .min_size(vec2(210., 96.).min(max))
            .max_size(max)
            .default_size(vec2(680., 660.).min(max))
            .vscroll(true)
            .show(ctx, |ui| {
                if p.interactive {
                    ui.label("Static preview. Active content is disabled.");
                }
                let style = markdown::Style::chat(t);
                ui.push_id(k, |ui| {
                    for (i, node) in p.nodes.iter().enumerate() {
                        pane::draw_node(ui, t, node, p, None, &style, (&k.0, i));
                        ui.add_space(8.);
                    }
                });
            });
        if !open {
            self.visible = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn document_probes_keep_versions_in_memory_and_ignore_script_content() {
        let mut docs = Probes::default();
        let mut p = json!({"document_id":"preview","version":1,"html":"<h1>First</h1><script>forbidden()</script>"});
        docs.put(&p).unwrap();
        docs.open(&p).unwrap();
        p["version"] = json!(2);
        assert!(docs.open(&p).is_err());
        p["html"] = json!("<p>Second</p>");
        docs.put(&p).unwrap();
        let first = &docs.pages[docs.visible.as_ref().unwrap()];
        assert!(first.interactive);
        assert_eq!(first.nodes.len(), 1);
        assert_eq!(first.quote(0).as_deref(), Some("First"));
        docs.open(&p).unwrap();
        assert_eq!(
            docs.pages[docs.visible.as_ref().unwrap()]
                .quote(0)
                .as_deref(),
            Some("Second")
        );
        p["version"] = json!(-1);
        assert!(docs.put(&p).is_err());
        p["version"] = json!(2);
        p["html"] = json!("x".repeat(512 * 1024 + 1));
        assert!(docs.put(&p).is_err());
        assert_eq!(docs.pages.len(), 2);
    }
}
