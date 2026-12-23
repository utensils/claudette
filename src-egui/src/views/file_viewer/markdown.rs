//! The per-tab source / rendered switch. Shortcut ownership
//! includes when focus is in a separate typing target.
use crate::{
    editor::{Doc, DocStatus},
    keymap::Keymap,
    state::AppState,
    theme::ThemeTokens,
    ui::{
        blocks::{
            self,
            loader::{self, Load},
        },
        markdown,
        pane_toolbar::{self, Segment},
    },
};
use egui::{Frame, Id, Margin, Rect, ScrollArea, Sense, Ui, pos2};

pub(super) const ACTION: &str = "file-viewer.toggle-markdown-preview";

pub(super) fn available(d: &Doc) -> bool {
    (d.status == DocStatus::Ready
        || matches!(&d.status, DocStatus::Large(text) if text.agent.is_some() && !text.truncated))
        && d.path.rsplit_once('.').is_some_and(|(_, ext)| {
            ["md", "mdx", "markdown"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
}

/// Was the shortcut of `action` pressed for this file?
pub(super) fn shortcut(ui: &Ui, s: &AppState, ws: &str, path: &str, action: &str) -> bool {
    if s.confirm.is_some()
        || s.palette.is_some()
        || s.finder.is_some()
        || s.os.shortcuts.is_some()
        || s.new_workspace.is_some()
        || s.explorer.edit.is_some()
        || egui::Popup::is_any_open(ui.ctx())
        || ui.memory(|m| {
            m.top_modal_layer().is_some()
                || m.focused().is_some_and(|id| {
                    id != Id::unique(("editor", ws, path)) && id != Id::unique(("files-tree", ws))
                })
        })
    {
        return false;
    }
    let Some(chord) =
        s.os.keymap
            .effective_of(action)
            .and_then(crate::keymap::parse)
    else {
        return false;
    };
    ui.input_mut(|i| {
        let mut hit = false;
        i.events.retain(|ev| {
            if let egui::Event::Key {
                key,
                physical_key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = ev
                && chord.matches(*key, *physical_key, *modifiers, cfg!(target_os = "macos"))
            {
                hit |= !*repeat;
                return false;
            }
            true
        });
        // ⌥ chords also type a character on macOS.
        if hit && chord.mods.alt && !chord.mods.command {
            i.events.retain(|ev| !matches!(ev, egui::Event::Text(_)));
        }
        hit
    })
}

/// The source / rendered switch, with its shortcut in the tooltips.
pub(super) fn buttons(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    map: &Keymap,
    active: bool,
) -> bool {
    let chord = map.effective_of(ACTION).map(|s| {
        crate::views::settings::sections::workspace::hotkeys::binding_label(
            Some(s),
            cfg!(target_os = "macos"),
        )
    });
    let segment = |glyph, key| {
        let mut seg = Segment::new(glyph, crate::i18n::t("chat", key));
        if let Some(chord) = &chord {
            seg.tip = format!("{} ({chord})", seg.label);
        }
        seg
    };
    let segments = [
        segment("code", "file_tooltip_source"),
        segment("docs", "file_tooltip_markdown_preview"),
    ];
    let id = ui.scope_id().with("md-mode");
    pane_toolbar::pair(ui, t, rect, id, usize::from(active), segments)
        .is_some_and(|i| (i == 1) != active)
}

fn local_image(source: &str, href: &str) -> Option<String> {
    let path = href.split(['?', '#']).next()?;
    let path = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    if path.contains([':', '\\', '\0'])
        || path.starts_with("//")
        || path
            .split('/')
            .any(|part| part == ".." || part.eq_ignore_ascii_case(".git"))
    {
        return None;
    }
    let dir = crate::explorer::parent(source);
    let relative = if let Some(absolute) = path.strip_prefix('/') {
        absolute.into()
    } else {
        let asset = path.strip_prefix("./").unwrap_or(&path);
        if dir.is_empty() {
            asset.to_owned()
        } else {
            format!("{dir}/{asset}")
        }
    };
    crate::ui::pictures::is_image(&relative).then_some(relative)
}

fn image(
    ui: &mut Ui,
    t: &ThemeTokens,
    host: &blocks::BlockHost,
    source: &str,
    image: &markdown::Image,
    assets: &mut Vec<String>,
) -> bool {
    let (alt, href) = (&image.alt, &image.url);
    let Some(root) = host.worktree.as_deref() else {
        return false;
    };
    let Some(path) = local_image(source, href) else {
        return false;
    };
    if assets.len() < 128 && !assets.contains(&path) {
        assets.push(path.clone());
    }
    match loader::workspace_image(ui.ctx(), root, &path) {
        Load::Ready(pic) => {
            let size = markdown::fit(image, pic.size, ui.available_width());
            let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().image(
                pic.texture.id(),
                r,
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                egui::Color32::WHITE,
            );
            if !alt.is_empty() {
                resp.on_hover_text(alt);
            }
        }
        Load::Loading => {
            ui.spinner();
        }
        Load::Error(e) => {
            ui.colored_label(t.c.text_muted, if alt.is_empty() { &path } else { alt })
                .on_hover_text(e);
        }
    }
    true
}

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, doc: &mut Doc, host: blocks::BlockHost) {
    let key = Id::unique(("markdown-file", &doc.workspace_id, &doc.path));
    let path = doc.path.clone();
    let pad = 32.0_f32.min(ui.available_width() * 0.075);
    let width = 880.0_f32.min(ui.available_width());
    let indent = (ui.available_width() - width) * 0.5;
    let mut assets = std::mem::take(&mut doc.preview_images);
    assets.clear();
    let blocks = doc.markdown_blocks();
    ScrollArea::vertical()
        .id_salt(key)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut content = ui.available_rect_before_wrap();
            content.min.x += indent;
            content.max.x -= indent;
            let mut col = ui.new_child(egui::UiBuilder::new().max_rect(content));
            Frame::NONE
                .inner_margin(Margin {
                    left: pad as i8,
                    right: pad as i8,
                    top: 24,
                    bottom: 40,
                })
                .show(&mut col, |ui| {
                    ui.set_max_width((width - 2.0 * pad).max(1.0));
                    let style = markdown::Style::preview(t, markdown::Surface::Body);
                    blocks::with_host(&ui.ctx().clone(), host.clone(), || {
                        markdown::render_with_images(ui, t, blocks, &style, key, |ui, p| {
                            image(ui, t, &host, &path, p, &mut assets)
                        });
                    });
                });
            ui.advance_cursor_after_rect(col.min_rect());
        });
    doc.preview_images = assets;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_markdown_assets_stay_relative_and_do_not_fetch_remote_content() {
        assert_eq!(
            local_image("docs/page.md", "./a%20b.png?v=3#x").as_deref(),
            Some("docs/a b.png")
        );
        assert_eq!(
            local_image("docs/page.md", "/art/logo.PNG").as_deref(),
            Some("art/logo.PNG")
        );
        for path in [
            "//site/1.png",
            "https://site/2.png",
            "file:///tmp/3.png",
            "%2e%2e/4.png",
            "a/%2e%2e/b.png",
            "..%5C5.png",
            ".git/1.png",
            "foo.md",
        ] {
            assert_eq!(local_image("docs/page.md", path), None);
        }
    }
    #[test]
    fn preview_keeps_edits_and_invalidates_just_the_changed_tab() {
        let mut doc = Doc::new("w", "docs/Page.MDX");
        doc.load("body");
        assert!(available(&doc));
        assert_eq!(
            doc.markdown_blocks(),
            [markdown::Block::Paragraph(markdown::parse_inline("body"))]
        );
        let first = doc.markdown_blocks().as_ptr();
        assert_eq!(doc.markdown_blocks().as_ptr(), first);
        doc.insert("# ", false);
        assert!(doc.is_dirty());
        assert_eq!(
            doc.markdown_blocks(),
            [markdown::Block::Heading {
                level: 1,
                text: markdown::parse_inline("body")
            }]
        );
        doc.undo();
        assert_eq!(
            doc.markdown_blocks(),
            [markdown::Block::Paragraph(markdown::parse_inline("body"))]
        );
        doc.preview = true;
        doc.move_to_path("plain.txt");
        assert!(!available(&doc));
        assert!(!doc.preview);
    }
}
