//! `tool_display_mode` (Settings → Appearance → "Group tool calls"): how a
//! turn's tool calls are laid out in the transcript.
//!
//! Grouping, breakdown and disclosure headers:
//!
//! - `grouped` (the default, and any value other than `inline`): a run of
//!   consecutive direct tools folds under one collapsed "N tool calls"
//!   header with a `Read ×3 · Edit` breakdown; consecutive calls to one MCP
//!   server fold under that server's name; two or more consecutive agents
//!   roll up under an expanded "N agents" header. Agents, skills, advisor
//!   consultations, document cards and workflows break a run and render on
//!   their own.
//! - `inline`: every call is its own row, as before grouping existed.
//!
//! Collapse state is UI-only egui memory keyed by the group's first tool use
//! id (`collapsedToolGroupKey`), so a choice made on a live turn survives
//! the turn completing. Never persisted.

use std::ops::Range;

use egui::{Frame, Id, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use super::tool_chip::Place;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{paint_edge_highlight, paint_focus_ring, radius, truncated};

/// The `tool_display_mode` app setting.
pub const SETTING: &str = "tool_display_mode";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToolDisplayMode {
    #[default]
    Grouped,
    Inline,
}

impl ToolDisplayMode {
    /// Only `inline` / `grouped` are accepted; anything else
    /// (absent, garbage) keeps the `grouped` default.
    pub fn from_setting(value: Option<&str>) -> Self {
        match value {
            Some("inline") => Self::Inline,
            _ => Self::Grouped,
        }
    }

    pub fn from_settings(settings: &std::collections::HashMap<String, String>) -> Self {
        Self::from_setting(settings.get(SETTING).map(String::as_str))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    /// A run of direct tools ("N tool calls").
    Tools,
    /// A run of calls to one MCP server (labelled with the server).
    Mcp,
    /// One agent / subagent call, rendered as its card.
    Agent,
    /// Two or more consecutive agents ("N agents").
    Agents,
    /// A skill, advisor, document card or workflow, or any call in inline
    /// mode: one row, no header.
    Single,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub kind: GroupKind,
    pub label: String,
    /// Indices into the turn's activity list (groups are always runs).
    pub range: Range<usize>,
}

/// `parseMcpToolName`: `mcp__<server>__<tool>`, or Antigravity's
/// `mcp_<server>_<tool>` (server without underscores).
pub fn parse_mcp(name: &str) -> Option<(&str, &str)> {
    if let Some(rest) = name.strip_prefix("mcp__") {
        // Non-greedy server: the first `__` after at least one char.
        let idx = rest.get(1..)?.find("__")? + 1;
        let (server, tool) = (&rest[..idx], &rest[idx + 2..]);
        return (!tool.is_empty()).then_some((server, tool));
    }
    let rest = name.strip_prefix("mcp_")?;
    let idx = rest.find('_')?;
    let (server, tool) = (&rest[..idx], &rest[idx + 1..]);
    (!server.is_empty() && !tool.is_empty()).then_some((server, tool))
}

fn is_agent(name: &str) -> bool {
    matches!(name, "Agent" | "Task")
}

/// `isDocCardActivity`: the `claudette` document tools that write a version.
fn is_doc_card(name: &str) -> bool {
    parse_mcp(name).is_some_and(|(server, tool)| {
        server == "claudette" && matches!(tool, "doc_create" | "doc_edit" | "doc_replace")
    })
}

/// Skills, advisor consultations, document cards and workflows are
/// first-class transcript entries, never bundled into a tool group.
fn is_standalone(name: &str) -> bool {
    matches!(name, "Skill" | "advisor" | "Workflow") || is_doc_card(name)
}

fn tool_call_label(n: usize) -> String {
    format!("{n} tool call{}", if n == 1 { "" } else { "s" })
}

/// The turn's last group also counts its messages (`TurnSummary`).
fn closing_label(label: &str, messages: i32, last: bool) -> String {
    if !last || messages <= 0 {
        return label.to_string();
    }
    let count = crate::i18n::tf("chat", "turn_summary_messages", &[("count", &messages)]);
    format!("{label}, {count}")
}

fn agents_label(n: usize) -> String {
    crate::i18n::tf("chat", "agents_group_label", &[("count", &n)])
}

/// Split a turn's tool names into display groups.
pub fn group(names: &[&str], mode: ToolDisplayMode) -> Vec<Group> {
    let single = |i: usize, name: &str| Group {
        kind: if is_agent(name) && mode == ToolDisplayMode::Grouped {
            GroupKind::Agent
        } else {
            GroupKind::Single
        },
        label: name.to_string(),
        range: i..i + 1,
    };
    if mode == ToolDisplayMode::Inline {
        return names
            .iter()
            .enumerate()
            .map(|(i, n)| single(i, n))
            .collect();
    }
    #[derive(PartialEq)]
    enum Run<'a> {
        None,
        Tools,
        Mcp(&'a str),
        Agents,
    }
    let mut out = Vec::new();
    let mut run = Run::None;
    let mut start = 0;
    let flush = |out: &mut Vec<Group>, run: &Run, start: usize, end: usize| {
        let n = end - start;
        match run {
            Run::None => {}
            _ if n == 0 => {}
            Run::Tools => out.push(Group {
                kind: GroupKind::Tools,
                label: tool_call_label(n),
                range: start..end,
            }),
            Run::Mcp(server) => out.push(Group {
                kind: GroupKind::Mcp,
                label: (*server).to_string(),
                range: start..end,
            }),
            Run::Agents if n == 1 => out.push(single(start, names[start])),
            Run::Agents => out.push(Group {
                kind: GroupKind::Agents,
                label: agents_label(n),
                range: start..end,
            }),
        }
    };
    for (i, name) in names.iter().enumerate() {
        let next = if is_agent(name) {
            Run::Agents
        } else if is_standalone(name) {
            Run::None
        } else if let Some((server, _)) = parse_mcp(name) {
            Run::Mcp(server)
        } else {
            Run::Tools
        };
        if next != run || next == Run::None {
            flush(&mut out, &run, start, i);
            start = i;
            run = next;
        }
        if run == Run::None {
            out.push(single(i, name));
            start = i + 1;
        }
    }
    flush(&mut out, &run, start, names.len());
    out
}

/// `toolBreakdown`: `Read ×3 · Edit · Bash`, first-seen order, at most
/// `max_names` distinct tools plus `+N`; empty for fewer than two calls.
pub fn breakdown(names: &[&str], max_names: usize) -> String {
    if names.len() < 2 {
        return String::new();
    }
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for name in names {
        let bare = parse_mcp(name).map_or(*name, |(_, tool)| tool);
        match counts.iter_mut().find(|(n, _)| *n == bare) {
            Some((_, c)) => *c += 1,
            None => counts.push((bare, 1)),
        }
    }
    let mut shown: Vec<String> = counts
        .iter()
        .take(max_names)
        .map(|(n, c)| {
            if *c > 1 {
                format!("{n} ×{c}")
            } else {
                (*n).to_string()
            }
        })
        .collect();
    if counts.len() > max_names {
        shown.push(format!("+{}", counts.len() - max_names));
    }
    shown.join(" · ")
}

/// Whether a group starts collapsed: tool and MCP groups do (on both sides
/// of the turn boundary); agent rollups start expanded.
pub fn collapsed_by_default(kind: GroupKind) -> bool {
    matches!(kind, GroupKind::Tools | GroupKind::Mcp)
}

/// One activity as the grouped renderer needs it.
pub struct Item<'a> {
    pub tool_use_id: &'a str,
    pub name: &'a str,
    pub reveal: bool,
    /// Set for agents, whose group sums them up.
    pub agent: Option<super::subagents::Brief>,
}

/// Draw `items` grouped per `mode`; `draw(ui, index, place)` paints one
/// activity. Returns the tasks to stop when a group's Stop all is pressed.
pub fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    cs: &str,
    items: &[Item<'_>],
    mode: ToolDisplayMode,
    // The turn's message count when `items` ends it, else 0.
    messages: i32,
    mut draw: impl FnMut(&mut Ui, usize, Place),
) -> Vec<String> {
    let mut stop = Vec::new();
    let names: Vec<&str> = items.iter().map(|i| i.name).collect();
    let single = match mode {
        ToolDisplayMode::Grouped => Place::Boxed,
        ToolDisplayMode::Inline => Place::Inline,
    };
    let inline = mode == ToolDisplayMode::Inline && !items.is_empty();
    let spacing = ui.spacing().item_spacing;
    if inline {
        ui.add_space(4.);
        ui.spacing_mut().item_spacing.y = 1.;
    }
    for g in group(&names, mode) {
        if !matches!(
            g.kind,
            GroupKind::Tools | GroupKind::Mcp | GroupKind::Agents
        ) {
            for i in g.range {
                draw(ui, i, single);
            }
            continue;
        }
        let first = items[g.range.start].tool_use_id;
        let id = Id::unique(("tool-group", cs, first, g.kind == GroupKind::Agents));
        let ids = items[g.range.clone()].iter().map(|i| i.tool_use_id);
        if super::subagents::revealing(ui, cs, ids) {
            ui.data_mut(|d| d.insert_temp(id, false));
        }
        let expanded_for_search = items[g.range.clone()].iter().any(|item| item.reveal);
        let collapsed = !expanded_for_search
            && ui
                .data(|d| d.get_temp::<bool>(id))
                .unwrap_or(collapsed_by_default(g.kind));
        let detail = if g.kind == GroupKind::Agents {
            String::new()
        } else {
            breakdown(&names[g.range.clone()], 4)
        };
        let label = closing_label(&g.label, messages, g.range.end == items.len());
        let header = Header {
            label: &label,
            breakdown: &detail,
            mcp: g.kind == GroupKind::Mcp,
            expanded: !collapsed,
        };
        let end = g.range.end;
        let place = |i| Place::Group {
            mcp: header.mcp,
            last: i + 1 == end,
        };
        ui.add_space(4.);
        let card = Frame::NONE
            .fill(t.c.surface_raised)
            .stroke(Stroke::new(1., t.c.border_subtle))
            .corner_radius(radius(t.radii.lg))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.set_width(ui.available_width());
                let clicked = if g.kind == GroupKind::Agents {
                    let agents = items[g.range.clone()].iter();
                    let briefs: Vec<_> = agents.filter_map(|i| i.agent.clone()).collect();
                    let (clicked, tasks) =
                        super::subagents::group_header(ui, t, id, &label, !collapsed, &briefs);
                    stop.extend(tasks);
                    clicked
                } else {
                    header.show(ui, t, id).clicked()
                };
                if clicked && !expanded_for_search {
                    super::transcript::hold::hold(ui);
                    ui.data_mut(|d| d.insert_temp(id, !collapsed));
                }
                if collapsed {
                    return;
                }
                for i in g.range {
                    divider(ui, t);
                    draw(ui, i, place(i));
                }
            })
            .response
            .rect;
        paint_edge_highlight(ui.painter(), card, t.radii.lg, t.c.edge_highlight);
        ui.add_space(4.);
    }
    if inline {
        ui.spacing_mut().item_spacing = spacing;
        ui.add_space(4.);
    }
    stop
}

fn divider(ui: &mut Ui, t: &ThemeTokens) {
    crate::ui::primitives::divider(ui, t.c.border_subtle);
}

struct Header<'a> {
    label: &'a str,
    breakdown: &'a str,
    mcp: bool,
    expanded: bool,
}

impl Header<'_> {
    /// `DisclosureHeader` in `.turnHeader`: chevron, optional connector
    /// glyph, label, breakdown.
    fn show(&self, ui: &mut Ui, t: &ThemeTokens, id: Id) -> egui::Response {
        let width = ui.available_width();
        let (_, rect) = ui.allocate_space(vec2(width, 28.0));
        let resp = ui.interact(rect, id.with("header"), Sense::click());
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(rect, radius(t.radii.lg - 1.), t.c.hover_bg_subtle);
        }
        if resp.has_focus() {
            paint_focus_ring(p, rect.shrink(3.), 4., t);
        }
        let mut x = rect.left() + 10.0;
        let chevron = Rect::from_center_size(pos2(x + 5., rect.center().y), Vec2::splat(10.));
        icons::text_chevron(p, chevron, !self.expanded, t.c.text_faint);
        x += 10.0 + 6.0;
        if self.mcp {
            icons::paint(
                p,
                Rect::from_min_size(pos2(x, rect.center().y - 7.0), Vec2::splat(14.0)),
                "connector",
                t.c.text_muted,
            );
            x += 14.0 + 6.0;
        }
        let lg = p.layout_no_wrap(
            self.label.to_string(),
            sans(12.0, Weight::Medium),
            t.c.text_muted,
        );
        let lw = lg.size().x;
        p.galley(
            pos2(x, rect.center().y - lg.size().y / 2.0),
            lg,
            t.c.text_muted,
        );
        x += lw + 6.0;
        let room = rect.right() - 10. - x;
        if !self.breakdown.is_empty() && room > 10. {
            let font = mono(11., Weight::Regular);
            let bg = truncated(ui, self.breakdown, font, t.c.text_faint, room);
            ui.painter().galley(
                pos2(x, rect.center().y - bg.size().y / 2.0),
                bg,
                t.c.text_faint,
            );
        }
        let label = if self.expanded {
            crate::i18n::tf(
                "chat",
                "disclosure_collapse_aria",
                &[("label", &self.label)],
            )
        } else {
            crate::i18n::tf("chat", "disclosure_expand_aria", &[("label", &self.label)])
        };
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(names: &[&str], mode: ToolDisplayMode) -> Vec<(GroupKind, String, Range<usize>)> {
        group(names, mode)
            .into_iter()
            .map(|g| (g.kind, g.label, g.range))
            .collect()
    }

    #[test]
    fn only_the_closing_group_counts_messages() {
        assert_eq!(
            closing_label("2 tool calls", 3, true),
            "2 tool calls, 3 messages"
        );
        assert_eq!(closing_label("2 tool calls", 3, false), "2 tool calls");
        assert_eq!(closing_label("2 tool calls", 0, true), "2 tool calls");
    }

    #[test]
    fn setting_parses_like_app_tsx() {
        assert_eq!(
            ToolDisplayMode::from_setting(None),
            ToolDisplayMode::Grouped
        );
        assert_eq!(
            ToolDisplayMode::from_setting(Some("grouped")),
            ToolDisplayMode::Grouped
        );
        assert_eq!(
            ToolDisplayMode::from_setting(Some("inline")),
            ToolDisplayMode::Inline
        );
        assert_eq!(
            ToolDisplayMode::from_setting(Some("compact")),
            ToolDisplayMode::Grouped
        );
        let mut m = std::collections::HashMap::new();
        m.insert(SETTING.to_string(), "inline".to_string());
        assert_eq!(ToolDisplayMode::from_settings(&m), ToolDisplayMode::Inline);
    }

    #[test]
    fn inline_mode_never_groups() {
        let names = ["Read", "Read", "Edit", "mcp__gh__issue", "Agent", "Agent"];
        let g = kinds(&names, ToolDisplayMode::Inline);
        assert_eq!(g.len(), 6);
        assert!(
            g.iter()
                .all(|(k, _, r)| *k == GroupKind::Single && r.len() == 1)
        );
    }

    #[test]
    fn grouped_mode_folds_runs_in_transcript_order() {
        let names = [
            "Read",
            "Read",
            "Edit",
            "mcp__github__get_issue",
            "mcp__github__list_prs",
            "mcp__linear__search",
            "Skill",
            "Bash",
            "Agent",
            "Agent",
            "Agent",
            "Grep",
            "Agent",
        ];
        let g = kinds(&names, ToolDisplayMode::Grouped);
        assert_eq!(
            g,
            vec![
                (GroupKind::Tools, "3 tool calls".into(), 0..3),
                (GroupKind::Mcp, "github".into(), 3..5),
                (GroupKind::Mcp, "linear".into(), 5..6),
                (GroupKind::Single, "Skill".into(), 6..7),
                (GroupKind::Tools, "1 tool call".into(), 7..8),
                (GroupKind::Agents, agents_label(3), 8..11),
                (GroupKind::Tools, "1 tool call".into(), 11..12),
                (GroupKind::Agent, "Agent".into(), 12..13),
            ]
        );
    }

    #[test]
    fn standalone_entries_break_runs_and_doc_cards_leave_the_mcp_group() {
        let names = [
            "mcp__claudette__doc_search",
            "mcp__claudette__doc_create",
            "mcp__claudette__doc_get",
            "advisor",
            "Workflow",
        ];
        let g = kinds(&names, ToolDisplayMode::Grouped);
        assert_eq!(
            g,
            vec![
                (GroupKind::Mcp, "claudette".into(), 0..1),
                (GroupKind::Single, "mcp__claudette__doc_create".into(), 1..2),
                (GroupKind::Mcp, "claudette".into(), 2..3),
                (GroupKind::Single, "advisor".into(), 3..4),
                (GroupKind::Single, "Workflow".into(), 4..5),
            ]
        );
        assert!(group(&[], ToolDisplayMode::Grouped).is_empty());
    }

    #[test]
    fn mcp_names_parse_like_the_ui() {
        assert_eq!(
            parse_mcp("mcp__github__get_issue"),
            Some(("github", "get_issue"))
        );
        assert_eq!(parse_mcp("mcp__a__b__c"), Some(("a", "b__c")));
        assert_eq!(
            parse_mcp("mcp_claudette_ask_user"),
            Some(("claudette", "ask_user"))
        );
        assert_eq!(parse_mcp("mcp____x"), None);
        assert_eq!(parse_mcp("Read"), None);
        assert_eq!(parse_mcp("mcp__only"), None);
    }

    #[test]
    fn breakdown_counts_and_caps() {
        assert_eq!(breakdown(&["Read"], 4), "");
        assert_eq!(
            breakdown(&["Read", "Read", "Edit", "Read", "Bash"], 4),
            "Read ×3 · Edit · Bash"
        );
        assert_eq!(
            breakdown(&["A", "B", "C", "D", "E", "F"], 4),
            "A · B · C · D · +2"
        );
        assert_eq!(
            breakdown(&["mcp__gh__issue", "mcp__gh__issue"], 4),
            "issue ×2"
        );
    }

    #[test]
    fn defaults_follow_the_ui() {
        assert!(collapsed_by_default(GroupKind::Tools));
        assert!(collapsed_by_default(GroupKind::Mcp));
        assert!(!collapsed_by_default(GroupKind::Agents));
    }
}
