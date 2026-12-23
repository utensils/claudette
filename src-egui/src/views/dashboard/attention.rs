//! Pending decisions on the dashboard.
use super::{place, text_width};
use crate::backend::{PromptInfo, PromptKind};
use crate::chat_state::direct_plan;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::{ThemeTokens, fonts::Type};
use crate::ui::{
    agent_status::{self, AgentState, GlyphSize},
    mascot::{self, MascotSize, Pose},
    primitives::{Button, Level, surface},
};
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Layout, Rect, Sense, Stroke, Ui, pos2, vec2};

struct Request<'a> {
    ws: &'a claudette::model::Workspace,
    session: &'a str,
    prompt: &'a PromptInfo,
}

/// One link per session and kind. A child permission and an approval
/// waiting in its parent both lead to the same control stack.
fn requests(s: &AppState) -> Vec<Request<'_>> {
    if s.agents.prompts.is_empty() {
        return vec![];
    }
    let mut items = Vec::new();
    for ws in s.active_workspaces().chain(s.remotes.active_workspaces()) {
        let order = s.sessions.get(&ws.id);
        let mut chats: Vec<_> = s
            .agents
            .prompts
            .iter()
            .filter(|(_, pending)| pending.first().is_some_and(|p| p.workspace_id == ws.id))
            .collect();
        // A background turn can reach a decision before the tabs are loaded.
        chats.sort_by_key(|(id, pending)| {
            (
                order
                    .and_then(|tabs| tabs.iter().position(|c| c.id == **id))
                    .unwrap_or(usize::MAX),
                pending[0].received,
            )
        });
        for (session, pending) in chats {
            for kind in [
                PromptKind::Question,
                PromptKind::Permission,
                PromptKind::Plan,
            ] {
                if let Some(p) = pending.iter().find(|p| p.info.kind == kind) {
                    items.push(Request {
                        ws,
                        session,
                        prompt: &p.info,
                    });
                }
            }
        }
    }
    items
}

fn plan_summary(markdown: &str) -> Option<String> {
    let line = markdown.lines().find_map(|line| {
        let line = line.trim();
        let stripped = line
            .split_once(char::is_whitespace)
            .and_then(|(prefix, body)| {
                let marker = matches!(prefix, "-" | "*" | "+")
                    || (prefix.len() <= 6 && prefix.bytes().all(|b| b == b'#'))
                    || prefix
                        .strip_suffix('.')
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
                marker.then(|| body.trim())
            })
            .unwrap_or(line);
        (!stripped.is_empty()).then_some(stripped)
    })?;
    if line.chars().nth(160).is_some() {
        Some(format!("{}...", line.chars().take(157).collect::<String>()))
    } else {
        Some(line.into())
    }
}

fn summary(p: &PromptInfo) -> String {
    match p.kind {
        PromptKind::Question => p
            .input
            .pointer("/questions/0/question")
            .and_then(|q| q.as_str())
            .filter(|q| !q.trim().is_empty())
            .unwrap_or_else(|| tr("dashboard", "needs_you_question_fallback"))
            .into(),
        PromptKind::Permission => tr("dashboard", "needs_you_approval").into(),
        PromptKind::Plan => direct_plan(&p.input)
            .and_then(plan_summary)
            .unwrap_or_else(|| tr("dashboard", "needs_you_plan").into()),
    }
}

/// The pending question or plan line of a workspace, if it has one.
pub(in crate::views) fn workspace_summary(s: &AppState, workspace_id: &str) -> Option<String> {
    requests(s)
        .into_iter()
        .find(|r| r.ws.id == workspace_id)
        .map(|r| summary(r.prompt))
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let items = requests(s);
    if items.is_empty() {
        return;
    }
    let mut open = None;
    surface(ui, t, Level::Raised, 0., |ui| {
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.), Sense::hover());
        place(
            ui,
            header.shrink2(vec2(16., 0.)),
            Layout::left_to_right(Align::Center),
            |ui| {
                mascot::mascot(ui, Pose::NeedsYou, MascotSize::S32, t);
                ui.add_space(10.);
                ui.painter().text(
                    ui.available_rect_before_wrap().left_center(),
                    egui::Align2::LEFT_CENTER,
                    tr("dashboard", "needs_you_title"),
                    Type::Title.font(),
                    t.c.text_primary,
                );
            },
        );
        for request in items {
            let repo = s
                .repo(&request.ws.repository_id)
                .map_or("", |r| r.name.as_str());
            if row(ui, t, &request, repo) {
                open = Some(Action::JumpToPrompt {
                    workspace_id: request.ws.id.clone(),
                    chat_session_id: request.session.into(),
                });
            }
        }
    });
    ui.add_space(24.);
    if let Some(action) = open {
        s.act(action);
    }
}

fn row(ui: &mut Ui, t: &ThemeTokens, item: &Request<'_>, repo: &str) -> bool {
    let (divider, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().hline(
        divider.x_range(),
        divider.center().y,
        Stroke::new(1., t.c.divider),
    );
    let (state, key, aria) = if item.prompt.kind == PromptKind::Plan {
        (
            AgentState::Plan,
            "needs_you_review_plan",
            "needs_you_review_plan_aria",
        )
    } else {
        (
            AgentState::NeedsYou,
            "needs_you_answer",
            "needs_you_answer_aria",
        )
    };
    let label = tr("dashboard", key);
    let button_w = text_width(ui, label, Type::Caption.font()) + 16.;
    let width = ui.available_width();
    let remaining = width - 32. - GlyphSize::X1.side() - 16.;
    let split = remaining < 320. + 16. + button_w;
    let body_w = if split {
        remaining
    } else {
        remaining - 16. - button_w
    };
    let mut name = LayoutJob::default();
    for (title, font, color, gap) in [
        (&*item.ws.name, Type::BodyStrong, t.c.text_primary, 0.),
        (repo, Type::Code, t.c.text_muted, 4.),
    ] {
        name.append(
            title,
            gap,
            TextFormat {
                font_id: font.font(),
                color,
                ..Default::default()
            },
        );
    }
    name.wrap.max_width = body_w.max(1.);
    name.wrap.max_rows = 1;
    name.wrap.break_anywhere = true;
    let name = ui.painter().layout_job(name);
    let mut message = LayoutJob::simple(
        summary(item.prompt),
        Type::Body.font(),
        t.c.text_muted,
        body_w.max(1.),
    );
    message.wrap.max_rows = 2;
    message.sections[0].format.line_height = Some(20.);
    let message = ui.painter().layout_job(message);
    let body_h = 24. + message.size().y.max(20.);
    let h = 32. + body_h + if split { 16. + 26. } else { 0. };
    let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let start = rect.min + vec2(16., 16.);
    let icon = Rect::from_center_size(
        start + vec2(GlyphSize::X1.side() / 2., body_h / 2.),
        egui::Vec2::splat(GlyphSize::X1.side()),
    );
    agent_status::paint(ui, icon, t, state, GlyphSize::X1, true);
    let x = icon.right() + 16.;
    ui.painter().galley(
        pos2(x, start.y + (20. - name.size().y) / 2.),
        name,
        t.c.text_primary,
    );
    ui.painter()
        .galley(pos2(x, start.y + 24.), message, t.c.text_muted);
    let pos = if split {
        start + vec2(0., body_h + 16.)
    } else {
        pos2(rect.right() - 16. - button_w, start.y + (body_h - 26.) / 2.)
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt((item.session, &item.prompt.tool_use_id))
            .max_rect(Rect::from_min_size(pos, vec2(button_w, 26.))),
    );
    let resp = Button::new(label).small().show(&mut child, t);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            tf("dashboard", aria, &[("name", &item.ws.name)]),
        )
    });
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{session, workspace};
    use claudette::model::WorkspaceStatus;
    use serde_json::json;

    #[test]
    fn order_is_by_workspace_then_tab_and_child_approvals_share_a_link() {
        let mut s = AppState {
            workspaces: vec![workspace("a"), workspace("old"), workspace("b")],
            ..AppState::default()
        };
        s.workspaces[1].status = WorkspaceStatus::Archived;
        s.sessions
            .insert("a".into(), vec![session("q", "a"), session("p", "a")]);
        let mut add = |ws: &str, tab: &str, id: &str, kind| {
            s.agents.add_prompt(ws.into(),tab.into(),PromptInfo{
                tool_use_id:id.into(),tool_name:String::new(),kind,
                input:json!({"codexPlanContent":"\n\n ##  Check the report\n- Other","questions":[{"question":"Next?"}]}),via_mcp:false
            });
        };
        use PromptKind::*;
        add("b", "background", "later", Question);
        add("old", "o", "archive", Plan);
        add("a", "p", "plan", Plan);
        add("a", "q", "worker", Permission);
        add("a", "q", "owner", Permission);
        add("a", "q", "question", Question);
        let rows = requests(&s);
        assert_eq!(
            rows.iter()
                .map(|r| (r.session, r.prompt.kind))
                .collect::<Vec<_>>(),
            vec![
                ("q", Question),
                ("q", Permission),
                ("p", Plan),
                ("background", Question)
            ]
        );
        assert_eq!(summary(rows[0].prompt), "Next?");
        assert_eq!(summary(rows[2].prompt), "Check the report");
        s.agents.resolve_prompt("q", "worker");
        assert_eq!(requests(&s)[1].prompt.tool_use_id, "owner");
    }

    #[test]
    fn plan_summary_stops_at_the_first_line_and_counts_unicode_characters() {
        assert_eq!(
            plan_summary("  \n  12.  Read notes\n * Second line").as_deref(),
            Some("Read notes")
        );
        assert_eq!(plan_summary("  \n"), None);
        assert_eq!(
            plan_summary(&"⚑".repeat(161)).unwrap(),
            format!("{}...", "⚑".repeat(157))
        );
    }
}
