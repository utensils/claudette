//! What a document links to: the header's "Replaces / Replaced by / links" and the confirmation in front of every web link.
//! Documents are agent-written, so a link's text may not match where it goes.

use claudette::model::{Document, DocumentLink, DocumentLinkKind, DocumentStatus, WorkspaceStatus};
use egui::{Context, OutputCommand, Ui};

use crate::backend::documents::Opened;
use crate::documents_state::DocsAction;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::ui::modal::Confirm;
use crate::ui::primitives::{label, text};

/// Ask before opening `url`, showing the full address.
pub(super) fn confirm(s: &mut AppState, url: &str) {
    let Some(url) = openable(url) else {
        return;
    };
    s.confirm = Some(Confirm {
        title: tr("documents", "open_link_title").into(),
        body: format!("{}\n\n{url}", tr("documents", "open_link_body")),
        confirm: tr("documents", "open_link_confirm").into(),
        danger: false,
        action: Action::OpenUrl(url),
    });
}

/// Where this frame's queued commands stand before a document is drawn.
pub(super) fn mark(ctx: &Context) -> usize {
    ctx.output(|o| o.commands.len())
}

/// Hold back the links clicked since `mark` and ask about the first.
pub(super) fn intercept(ctx: &Context, s: &mut AppState, mark: usize) {
    let mut url = None;
    ctx.output_mut(|o| {
        let mut i = 0;
        o.commands.retain(|c| {
            i += 1;
            match c {
                OutputCommand::OpenUrl(open) if i > mark => {
                    url.get_or_insert_with(|| open.url.clone());
                    false
                }
                _ => true,
            }
        });
    });
    if let Some(url) = url {
        confirm(s, &url);
    }
}

/// One entry of the header's line, in order.
#[derive(Debug, PartialEq)]
enum Part {
    /// An agent or the CLI asked for acceptance.
    Proposed,
    Text(String),
    Replaces(String),
    ReplacedBy(String),
    Links,
}

fn parts(d: &Document) -> Vec<Part> {
    let mut out = Vec::new();
    if super::model::acceptance_proposed(d) {
        out.push(Part::Proposed);
    }
    let who = super::model::meta_line(d);
    if !who.is_empty() {
        out.push(Part::Text(who));
    }
    out.extend(d.supersedes.clone().map(Part::Replaces));
    out.extend(d.superseded_by.clone().map(Part::ReplacedBy));
    if let Some(v) = d.accepted_version
        && d.status == DocumentStatus::Accepted
    {
        out.push(Part::Text(tf(
            "documents",
            "lifecycle.accepted_at_version",
            &[("version", &v)],
        )));
    }
    if !d.links.is_empty() {
        out.push(Part::Links);
    }
    out
}

/// The address a document's link may open (`toOpenableUrl`): a web page with
/// no credentials in it. Both what was written and what is opened stay within
/// RFC 3986's characters, with whole `%` escapes and at most 2048 of them.
pub(crate) fn openable(url: &str) -> Option<String> {
    let plain = |u: &str| {
        u.len() <= 2048
            && u.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b))
    };
    if !plain(url) {
        return None;
    }
    let url = crate::os::clipboard::normalized_url(url)?;
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let escaped = url.split('%').skip(1).all(|after| {
        let hex = after.as_bytes().get(..2);
        hex.is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit))
    });
    (plain(&url) && escaped && !authority.is_empty() && !authority.contains('@')).then_some(url)
}

fn clip(s: &str) -> String {
    super::model::clip(s, super::model::MAX_META_TEXT)
}

/// "Written by … · for … · reviewed by … · Replaces … · links …", every
/// string drawn as clipped text and each link openable or plain.
pub(super) fn meta(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, o: &Opened) {
    let d = &o.document;
    let plain = |ui: &mut Ui, value: &str| label(ui, text(value, Type::Caption, t.c.text_dim));
    for (i, part) in parts(d).iter().enumerate() {
        if i > 0 {
            plain(ui, "·");
        }
        match part {
            Part::Proposed => {
                let color = t.c.accent_warning;
                let value = tr("documents", "lifecycle.acceptance_requested");
                label(ui, text(value, Type::Caption, color));
            }
            Part::Text(value) => {
                plain(ui, value);
            }
            Part::Replaces(id) => {
                plain(ui, tr("documents", "lifecycle.replaces"));
                document(ui, s, t, o, id, None);
            }
            Part::ReplacedBy(id) => {
                plain(ui, tr("documents", "lifecycle.replaced_by"));
                document(ui, s, t, o, id, None);
            }
            Part::Links => {
                plain(ui, tr("documents", "lifecycle.links"));
                for (i, l) in d.links.iter().enumerate() {
                    if i > 0 {
                        plain(ui, ",");
                    }
                    meta_link(ui, s, t, o, l);
                }
            }
        }
    }
}

fn link(ui: &mut Ui, t: &ThemeTokens, value: &str) -> bool {
    let value = text(value, Type::Caption, t.c.text_muted).underline();
    ui.link(value).clicked()
}

/// Another document by its title, never its id.
fn document(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    o: &Opened,
    id: &str,
    fallback: Option<&str>,
) {
    let Some(title) = o.titles.get(id) else {
        let gone = fallback.map_or_else(
            || tr("documents", "lifecycle.document_unavailable").into(),
            clip,
        );
        label(ui, text(gone, Type::Caption, t.c.text_dim));
        return;
    };
    if link(ui, t, &clip(title)) {
        s.act(Action::Documents(DocsAction::Open {
            id: id.to_owned(),
            number: None,
            prefer_pane: true,
        }));
    }
}

fn meta_link(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, o: &Opened, l: &DocumentLink) {
    let name = clip(
        l.label
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or(&l.target),
    );
    let plain = |ui: &mut Ui| label(ui, text(name.as_str(), Type::Caption, t.c.text_dim));
    match l.kind {
        DocumentLinkKind::Document => document(ui, s, t, o, &l.target, l.label.as_deref()),
        DocumentLinkKind::Workspace => {
            // A file opens only while the workspace it was written in exists.
            let workspace = o.document.provenance.workspace_id.as_deref().filter(|id| {
                s.workspace(id)
                    .is_some_and(|w| w.status == WorkspaceStatus::Active)
            });
            let Some(workspace_id) = workspace.map(str::to_owned) else {
                plain(ui);
                return;
            };
            if link(ui, t, &name) {
                s.act(Action::SelectWorkspace(workspace_id.clone()));
                s.act(Action::OpenFileAt {
                    workspace_id,
                    path: l.target.clone(),
                    jump: crate::editor::Jump::Caret(1),
                });
            }
        }
        DocumentLinkKind::Url => match openable(&l.target) {
            Some(url) => {
                if link(ui, t, &name) {
                    confirm(s, &url);
                }
            }
            None => {
                plain(ui);
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_clicked_in_a_document_waits_for_confirmation() {
        let ctx = Context::default();
        let mut s = AppState::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab("https://before.test"));
            let start = mark(ui.ctx());
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab("https://evil.test/path"));
            intercept(ui.ctx(), &mut s, start);
        });
        out.textures_delta.clear();
        let opened: Vec<_> = out
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                OutputCommand::OpenUrl(o) => Some(o.url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(opened, ["https://before.test"]);
        let c = s.confirm.expect("a confirmation");
        assert!(c.body.contains("https://evil.test/path"));
        assert!(matches!(c.action, Action::OpenUrl(u) if u == "https://evil.test/path"));
    }

    fn document_record(extra: serde_json::Value) -> Document {
        let mut v = serde_json::json!({
            "id": "d", "title": "Plan", "description": "", "status": "accepted", "pinned": false,
            "archived": false, "current_version": 2, "accepted_version": 2,
            "created_at": "", "updated_at": "", "tags": [], "reviewers": ["Ana"],
            "links": [{ "kind": "url", "target": "https://x.test", "label": null }],
            "supersedes": "old", "superseded_by": null, "author": "Sam",
            "provenance": {
                "harness": null, "repository_id": null, "repository_name": null,
                "workspace_id": null, "workspace_name": null,
                "chat_session_id": null, "chat_message_id": null
            }
        });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_header_line_follows_the_reference_order() {
        let d = document_record(serde_json::json!({}));
        assert_eq!(
            parts(&d),
            [
                Part::Text("Written by Sam · reviewed by Ana".into()),
                Part::Replaces("old".into()),
                Part::Text("Accepted at v2".into()),
                Part::Links,
            ]
        );
        assert_eq!(
            openable("https://x.test/a"),
            Some("https://x.test/a".into())
        );
        assert_eq!(openable("mailto:a@x.test"), None);
        assert_eq!(openable("https://user:pw@x.test/"), None);

        // Static preview confirmation must enforce the same `openable` rules.
        let mut s = AppState::default();
        for blocked in [
            "https://bank.example@evil.example/",
            "mailto:a@x.test",
            &format!("https://x.test/{}", "a".repeat(2100)),
        ] {
            confirm(&mut s, blocked);
            assert!(s.confirm.is_none(), "confirm must reject {blocked}");
        }
    }
}
