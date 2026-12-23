//! The sidebar's factory group counts workspaces with pending chats separately from
//! the owner tasks in the factory inbox. A hidden worker is a jump target.
use crate::i18n::tf;
use crate::state::{Action, AppState};
use crate::theme::{ThemeTokens, fonts::Type};
use crate::ui::primitives::paint_focus_ring;
use claudette::model::{AgentStatus, WorkspaceStatus};
use egui::{Color32, Rect, Response, Sense, Ui, pos2, vec2};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Jump {
    pub workspace: String,
    chat: Option<String>,
}

impl Jump {
    pub fn into_action(self) -> Action {
        if let Some(chat_session_id) = self.chat {
            Action::JumpToPrompt {
                workspace_id: self.workspace,
                chat_session_id,
            }
        } else {
            Action::SelectWorkspace(self.workspace)
        }
    }
}

#[derive(Default)]
pub struct Rollup {
    running: usize,
    attention: usize,
    unread: usize,
    total: usize,
    first_attention: Option<Jump>,
    first_unread: Option<Jump>,
    /// What the factory's Overview counts as waiting on the owner, once read.
    needs_you: Option<usize>,
}

impl Rollup {
    pub fn of(s: &AppState, lead: usize, workers: &[usize], collapsed: bool) -> Self {
        let mut out = Self {
            needs_you: s
                .factory
                .member(&s.workspaces[lead].id)
                .and_then(|m| s.factory.snapshot(&m.factory_id))
                .map(|snap| {
                    let needs = snap.overview.needs_you.iter();
                    needs.filter(|n| !n.budget_reached).count()
                }),
            ..Self::default()
        };
        for i in workers.iter().copied().chain([lead]) {
            let ws = &s.workspaces[i];
            if ws.status != WorkspaceStatus::Active {
                continue;
            }
            let id = &ws.id;
            out.total += usize::from(collapsed);
            let busy = matches!(
                ws.agent_status,
                AgentStatus::Running | AgentStatus::Compacting
            ) || s.live.values().any(|l| l.workspace_id == *id)
                || (i != lead && s.factory.member(id).is_some_and(|m| m.running > 0));
            out.running += usize::from(busy);
            let chat = s
                .agents
                .prompts
                .iter()
                .filter_map(|(cs, list)| {
                    let p = list.first()?;
                    (p.workspace_id == *id).then_some((p.received, cs))
                })
                .min()
                .map(|(_, cs)| cs)
                .or_else(|| {
                    s.sessions
                        .get(id)?
                        .iter()
                        .find(|c| c.needs_attention)
                        .map(|c| &c.id)
                });
            if let Some(cs) = chat {
                out.attention += 1;
                out.first_attention.get_or_insert_with(|| Jump {
                    workspace: id.clone(),
                    chat: Some(cs.clone()),
                });
            }
            if !busy && s.unseen_done.contains(id) {
                out.unread += 1;
                out.first_unread.get_or_insert_with(|| Jump {
                    workspace: id.clone(),
                    chat: None,
                });
            }
        }
        out
    }

    pub fn layout(&self, ui: &Ui, t: &ThemeTokens, width: f32) -> Pills {
        let mut pills = Pills {
            width: 28.,
            items: Vec::new(),
        };
        // Protect the name, chevron, status glyph and hover archive action.
        let mut free = (width - 52. - 60. - 8. - pills.width).max(0.);
        let mut targets = usize::from(self.attention > 0) + usize::from(self.unread > 0);
        for (key, n, fg, target) in [
            (
                "factory_attention_pill",
                self.attention,
                t.c.badge_ask,
                &self.first_attention,
            ),
            (
                "factory_unread_pill",
                self.unread,
                t.c.badge_done,
                &self.first_unread,
            ),
            ("factory_running_pill", self.running, t.c.text_muted, &None),
            ("factory_workspace_count", self.total, t.c.text_dim, &None),
        ] {
            if n == 0 {
                continue;
            }
            if target.is_some() {
                targets -= 1;
            }
            let available = free - 26. * targets as f32;
            let title = tf("sidebar", key, &[("count", &n)]);
            let paint = |s: String| ui.painter().layout_no_wrap(s, Type::Micro.font(), fg);
            let mut g = paint(title.clone());
            if g.size().x + 18. > available {
                if target.is_none() {
                    continue;
                }
                g = paint(n.to_string());
            }
            let w = g.size().x + 18.;
            if w > available {
                continue;
            }
            free -= w;
            pills.width += w;
            let at = if key == "factory_running_pill" {
                0
            } else {
                pills.items.len()
            };
            // The pill and the Overview count different things; say both.
            let note = self
                .needs_you
                .filter(|_| key == "factory_attention_pill")
                .map(|needs| {
                    tf(
                        "sidebar",
                        "factory_attention_pill_needs_you",
                        &[("attention", &n), ("needs", &needs)],
                    )
                });
            pills.items.insert(
                at,
                Pill {
                    note,
                    key,
                    title,
                    g,
                    target: target.clone(),
                    count: key == "factory_workspace_count",
                },
            );
        }
        pills
    }
}

pub struct Pills {
    pub width: f32,
    items: Vec<Pill>,
}
struct Pill {
    note: Option<String>,
    key: &'static str,
    title: String,
    g: Arc<egui::Galley>,
    target: Option<Jump>,
    count: bool,
}

impl Pills {
    pub fn show(self, ui: &mut Ui, t: &ThemeTokens, row: &Response, tooltip: &str) -> Option<Jump> {
        let mut x = row.rect.right() - 8. - self.width + 6.;
        let y = row.rect.center().y;
        let mut over_pill = false;
        for item in self.items {
            let w = item.g.size().x + 12.;
            let r = Rect::from_min_size(pos2(x, y - 7.), vec2(w, 14.));
            let mut bg = if item.count {
                Color32::TRANSPARENT
            } else {
                t.c.hover_bg
            };
            if let Some(jump) = item.target {
                let resp = ui
                    .interact(
                        r.expand2(vec2(1., 4.)),
                        row.id.with(item.key),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(item.note.as_ref().unwrap_or(&item.title));
                resp.widget_info(|| {
                    let name = match &item.note {
                        Some(note) => format!("{}. {note}", item.title),
                        None => item.title.clone(),
                    };
                    egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                });
                if resp.hovered() {
                    over_pill = true;
                    bg = t.c.selected_bg;
                }
                if resp.has_focus() {
                    paint_focus_ring(ui.painter(), r, 8., t);
                }
                if resp.clicked() {
                    return Some(jump);
                }
            }
            ui.painter().rect_filled(r, 8., bg);
            ui.painter()
                .galley(r.center() - item.g.size() * 0.5, item.g, t.c.text_primary);
            x += w + 6.;
        }
        if !over_pill && row.hovered() {
            row.clone().on_hover_text(tooltip);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{session, workspace};
    #[test]
    fn collapsed_factory_counts_workspaces_once_and_prefers_hidden_children() {
        let mut s = AppState::default();
        for id in ["lead", "b", "a"] {
            s.workspaces.push(workspace(id));
            let mut first = session(&format!("{id}-chat"), id);
            first.needs_attention = true;
            s.sessions.insert(id.to_owned(), vec![first.clone(), first]);
        }
        s.unseen_done.insert("lead".into());
        s.unseen_done.insert("a".into());
        s.workspaces[0].agent_status = AgentStatus::Running;
        let r = Rollup::of(&s, 0, &[2, 1], true);
        assert_eq!((r.total, r.running, r.attention, r.unread), (3, 1, 3, 1));
        assert_eq!(r.first_unread.unwrap().workspace, "a");
        assert!(
            matches!(r.first_attention.unwrap().into_action(),Action::JumpToPrompt{workspace_id,chat_session_id} if workspace_id=="a"&&chat_session_id=="a-chat")
        );
        let filtered = Rollup::of(&s, 0, &[], false);
        assert_eq!((filtered.total, filtered.attention), (0, 1));
        assert_eq!(filtered.first_attention.unwrap().workspace, "lead");
    }
}
