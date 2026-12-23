//! Launched agents and live descendants share the sidebar's
//! styling. Only a registered run offers Stop. Pids are informational.
use crate::format::format_elapsed_compact;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::{
    agent_status::{self, AgentState, GlyphSize},
    primitives::{icon_button_sized, truncated},
};
use claudette::model::{ChildRun, ChildRunStatus as Status};
use claudette::process_tree::AgentCli;
use claudette::process_watch::ChildProcess;
use egui::{Rect, Sense, Ui, pos2, vec2};
use std::collections::{HashMap, HashSet};

fn run_name(run: &ChildRun) -> &str {
    run.name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&run.command)
}

fn elapsed(run: &ChildRun) -> Option<u64> {
    let start = chrono::DateTime::parse_from_rfc3339(&run.started_at)
        .ok()?
        .timestamp_millis();
    let end = match &run.finished_at {
        Some(time) => chrono::DateTime::parse_from_rfc3339(time)
            .ok()?
            .timestamp_millis(),
        None => chrono::Utc::now().timestamp_millis(),
    };
    Some(end.saturating_sub(start).max(0) as u64 / 1000)
}

fn harness(name: &str) -> &str {
    match name {
        "claude" => "Claude",
        "codex" => "Codex",
        "gemini" => "Gemini",
        "antigravity" => "Antigravity",
        "cursor_agent" => "Cursor Agent",
        "copilot" => "Copilot",
        other => other,
    }
}

fn one_line(ui: &Ui, area: Rect, top: f32, label: &str, font: egui::FontId, color: egui::Color32) {
    let galley = truncated(ui, label, font, color, area.width());
    ui.painter().galley(pos2(area.left(), top), galley, color);
}

fn icon(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    salt: &str,
    glyph: &str,
    tip: &str,
    enabled: bool,
) -> egui::Response {
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect));
    if !enabled {
        child.disable();
    }
    icon_button_sized(
        &mut child,
        t,
        glyph,
        tip,
        false,
        14.,
        (rect.width() - 14.) / 2.,
    )
}

fn status_glyph(ui: &Ui, t: &ThemeTokens, r: Rect, state: AgentState) {
    let size = GlyphSize::X1;
    agent_status::paint(
        ui,
        Rect::from_min_size(r.left_top() + vec2(8., 9.), egui::Vec2::splat(size.side())),
        t,
        state,
        size,
        true,
    );
}

pub(super) fn launched(ui: &mut Ui, t: &ThemeTokens, runs: &[ChildRun]) -> Option<String> {
    if runs.is_empty() {
        return None;
    }
    super::section(
        ui,
        t,
        tr("sidebar", "child_runs_title"),
        tr("sidebar", "child_runs_aria"),
        Some(runs.len().to_string()),
    );
    let mut stop = None;
    for r in runs {
        ui.push_id(&r.id, |ui| {
            let running = r.status == Status::Running;
            let (state, label) = match r.status {
                Status::Running if r.stop_requested => (AgentState::Running, "child_runs_stopping"),
                Status::Running => (AgentState::Running, "child_runs_status_running"),
                Status::Completed => (AgentState::Done, "child_runs_status_completed"),
                Status::Failed => (AgentState::Stopped, "child_runs_status_failed"),
                Status::Stopped => (AgentState::Stopped, "child_runs_status_stopped"),
                Status::Lost => (AgentState::Stopped, "child_runs_status_lost"),
            };
            let x = 8. + GlyphSize::X1.side() + 8.;
            let trail = if running { 36. } else { 0. };
            let available = (ui.available_width() - x - trail - 8.).max(1.);
            let summary = r.summary.as_ref().filter(|s| !s.is_empty()).map(|text| {
                ui.painter().layout(
                    text.clone(),
                    Type::Caption.font(),
                    t.c.text_muted,
                    available,
                )
            });
            let mut meta = vec![tr("sidebar", label).to_owned()];
            if let Some(age) = elapsed(r) {
                meta.push(format_elapsed_compact(age));
            }
            if let Some(code) = r.exit_code {
                meta.push(tf("sidebar", "child_runs_exit_code", &[("code", &code)]));
            }
            if let Some(name) = r.harness.as_deref() {
                meta.push(harness(name).to_owned());
            }
            // Keep exit and its code together. A narrow pane or large
            // font may need a second line instead of an ellipsis.
            let mut lines = String::new();
            let mut line = String::new();
            for item in meta {
                let joined = format!("{line} · {item}");
                if line.is_empty() {
                    line = item;
                } else if ui
                    .painter()
                    .layout_no_wrap(joined.clone(), mono(11., Weight::Regular), t.c.text_muted)
                    .size()
                    .x
                    <= available
                {
                    line = joined;
                } else {
                    lines.push_str(&line);
                    lines.push('\n');
                    line = item;
                }
            }
            lines.push_str(&line);
            let word = lines
                .find(" · ")
                .or(lines.find('\n'))
                .unwrap_or(lines.len());
            let mut job = egui::text::LayoutJob::default();
            for (part, font) in [
                (&lines[..word], Type::Micro.font()),
                (&lines[word..], mono(11., Weight::Regular)),
            ] {
                let format = egui::TextFormat::simple(font, t.c.text_muted);
                job.append(part, 0., format);
            }
            job.wrap.max_width = available;
            let meta = ui.painter().layout_job(job);
            let meta_h = meta.size().y.max(16.);

            let summary_h = summary.as_ref().map_or(0., |g| g.size().y.max(18.6));
            let log_h = if r.log_path.is_empty() { 0. } else { 24. };
            let (rect, _) = ui.allocate_exact_size(
                vec2(ui.available_width(), 32. + meta_h + summary_h + log_h),
                Sense::hover(),
            );
            if !ui.is_rect_visible(rect) {
                return;
            }
            status_glyph(ui, t, rect, state);
            let mut area = rect.shrink2(vec2(8., 6.));
            area.min.x = rect.left() + x;
            area.max.x -= trail;
            one_line(
                ui,
                area,
                area.top(),
                run_name(r),
                Type::BodyStrong.font(),
                t.c.text_primary,
            );
            ui.interact(
                Rect::from_min_size(area.min, vec2(area.width(), 20.)),
                ui.scope_id().with("command"),
                Sense::hover(),
            )
            .on_hover_text(&r.command);
            let y = area.top() + 20.;
            if let Some(galley) = summary {
                ui.painter()
                    .galley(pos2(area.left(), y), galley, t.c.text_muted);
            }
            let y = y + summary_h;
            ui.painter()
                .galley(pos2(area.left(), y), meta, t.c.text_muted);
            let tip = if r.status == Status::Lost {
                tr("sidebar", "child_runs_lost_hint")
            } else {
                &lines
            };
            ui.interact(
                Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), meta_h)),
                ui.scope_id().with("meta"),
                Sense::hover(),
            )
            .on_hover_text(tip);
            if !r.log_path.is_empty() {
                let p = Rect::from_min_size(pos2(area.right() - 24., y + meta_h), vec2(24., 24.));
                let path =
                    Rect::from_min_max(pos2(area.left(), p.top()), pos2(p.left() - 4., p.bottom()));
                one_line(
                    ui,
                    path,
                    path.top() + 4.,
                    &r.log_path,
                    Type::Meta.font(),
                    t.c.text_dim,
                );
                ui.interact(path, ui.scope_id().with("path"), Sense::hover())
                    .on_hover_text(&r.log_path);
                let copied = ui.scope_id().with("copied");
                let now = ui.input(|i| i.time);
                let done = ui.data(|d| d.get_temp::<f64>(copied).is_some_and(|v| v > now));
                let (glyph, tip) = if done {
                    ("check", "child_runs_log_copied")
                } else {
                    ("copy", "child_runs_copy_log")
                };
                if icon(ui, t, p, "copy", glyph, tr("sidebar", tip), true).clicked() {
                    ui.ctx().copy_text(r.log_path.clone());
                    ui.data_mut(|d| d.insert_temp(copied, now + 1.5));
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(1510));
                }
            }
            if running {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(1));
                let p = Rect::from_min_size(pos2(rect.right() - 36., area.top()), vec2(28., 28.));
                let tip = if r.stop_requested {
                    "child_runs_stopping"
                } else {
                    "child_runs_stop"
                };
                let enabled = !r.stop_requested;
                let resp = icon(ui, t, p, "stop", "stop", tr("sidebar", tip), enabled);
                let name = tf("sidebar", "child_runs_stop_aria", &[("name", &run_name(r))]);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &name));
                if resp.clicked() {
                    stop = Some(r.id.clone());
                }
            }
        });
    }
    ui.add_space(8.);
    stop
}

struct Node<'a> {
    process: &'a ChildProcess,
    run: Option<&'a ChildRun>,
    depth: usize,
    focused: bool,
}

/// Order siblings by start time. Keep each CLI or registered launcher,
/// its ancestors and descendants. Unrelated helper branches can be expanded.
fn tree<'a>(processes: &'a [ChildProcess], runs: &'a [ChildRun]) -> Vec<Node<'a>> {
    let by_pid: HashMap<_, _> = processes.iter().map(|p| (p.pid, p)).collect();
    let launched: HashMap<_, _> = runs
        .iter()
        .filter(|r| r.status == Status::Running)
        .map(|r| (r.pid, r))
        .collect();
    let mut order = processes.iter().collect::<Vec<_>>();
    order.sort_by_key(|p| (p.started_at_ms.unwrap_or_default(), p.pid));
    let mut roots = Vec::new();
    let mut children = HashMap::<_, Vec<_>>::new();
    let mut keep = HashSet::new();
    for &p in &order {
        if p.ppid == p.pid || !by_pid.contains_key(&p.ppid) {
            roots.push(p);
        } else {
            children.entry(p.ppid).or_default().push(p);
        }
        if p.agent_cli.is_some() || launched.contains_key(&p.pid) {
            let mut current = Some(p);
            while let Some(item) = current {
                if !keep.insert(item.pid) {
                    break;
                }
                current = by_pid.get(&item.ppid).copied();
            }
        }
    }
    // A sample can contain a recycled pid. Visit any cycle once even
    // when it is unreachable from a root.
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut stack = Vec::new();
    for root in roots.into_iter().chain(order) {
        stack.push((root, 0, false));
        while let Some((p, depth, in_branch)) = stack.pop() {
            if !seen.insert(p.pid) {
                continue;
            }
            let run = launched.get(&p.pid).copied();
            let branch = in_branch || run.is_some() || p.agent_cli.is_some();
            let focused = branch || keep.is_empty() || keep.contains(&p.pid);
            rows.push(Node {
                process: p,
                run,
                depth,
                focused,
            });
            if let Some(kids) = children.get(&p.pid) {
                stack.extend(kids.iter().rev().map(|&child| (child, depth + 1, branch)));
            }
        }
    }
    rows
}

fn cli_name(cli: AgentCli) -> &'static str {
    match cli {
        AgentCli::Claude => "Claude",
        AgentCli::Codex => "Codex",
        AgentCli::Antigravity => "Antigravity",
        AgentCli::CursorAgent => "Cursor Agent",
        AgentCli::Gemini => "Gemini",
        AgentCli::Copilot => "Copilot",
    }
}

pub(super) fn processes(
    ui: &mut Ui,
    t: &ThemeTokens,
    cs: &str,
    items: &[ChildProcess],
    runs: &[ChildRun],
) {
    if items.is_empty() {
        return;
    }
    let rows = tree(items, runs);
    let hidden = rows.iter().filter(|row| !row.focused).count();
    super::section(
        ui,
        t,
        tr("sidebar", "child_processes_title"),
        tr("sidebar", "child_processes_aria"),
        Some(rows.len().to_string()),
    );
    let key = ui.scope_id().with(("all-processes", cs));
    let all = ui.data(|d| d.get_temp::<bool>(key).unwrap_or_default());
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    for node in rows.iter().filter(|node| all || node.focused) {
        let p = node.process;
        let indent = (node.depth.min(6) as f32 * 12.).min((ui.available_width() - 116.).max(0.));
        let (mut rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
        if !ui.is_rect_visible(rect) {
            continue;
        }
        rect.min.x += indent;
        status_glyph(ui, t, rect, AgentState::Running);
        let mut area = rect.shrink2(vec2(8., 6.));
        area.min.x += GlyphSize::X1.side() + 8.;
        let cmd = match node.run {
            Some(r) => run_name(r),
            None if !p.argv_summary.is_empty() => &p.argv_summary,
            _ => &p.name,
        };
        let mut meta = Vec::new();
        if node.run.is_some() {
            meta.push(tr("sidebar", "child_runs_run_badge"));
        } else if let Some(cli) = p.agent_cli {
            meta.push(cli_name(cli));
        }
        if cmd != p.name {
            meta.push(&p.name);
        }
        let pid = tf("sidebar", "child_processes_pid", &[("pid", &p.pid)]);
        meta.push(&pid);
        one_line(
            ui,
            area,
            area.top() + 17.,
            &meta.join(" · "),
            mono(11., Weight::Regular),
            t.c.text_muted,
        );
        if let Some(start) = p.started_at_ms {
            let age = format_elapsed_compact(now.saturating_sub(start) / 1000);
            let bounds = ui.painter().text(
                area.right_top(),
                egui::Align2::RIGHT_TOP,
                age,
                mono(11., Weight::Regular),
                t.c.text_muted,
            );
            area.max.x = bounds.left() - 8.;
        }
        one_line(
            ui,
            area,
            area.top(),
            cmd,
            Type::Meta.font(),
            t.c.text_primary,
        );
        if !p.argv_summary.is_empty() {
            response.on_hover_text(&p.argv_summary);
        }
    }
    if hidden > 0 {
        let caption = if all {
            tr("sidebar", "child_processes_show_agents").to_owned()
        } else {
            tf("sidebar", "child_processes_show_all", &[("count", &hidden)])
        };
        if ui
            .add(
                egui::Button::new(
                    egui::RichText::new(caption)
                        .font(Type::Caption.font())
                        .color(t.c.text_muted),
                )
                .frame(false)
                .wrap(),
            )
            .clicked()
        {
            ui.data_mut(|d| d.insert_temp(key, !all));
        }
    }
    ui.add_space(8.);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn child(pid: u32, ppid: u32) -> ChildProcess {
        ChildProcess {
            pid,
            ppid,
            name: "helper".into(),
            argv_summary: String::new(),
            agent_cli: None,
            started_at_ms: Some(pid as u64),
        }
    }
    #[test]
    fn focus_keeps_agent_ancestors_and_children_but_hides_other_helpers() {
        let mut rows = [
            child(4, 2),
            child(3, 1),
            child(2, 1),
            child(1, 0),
            child(7, 7),
            child(5, 6),
            child(6, 5),
        ];
        assert!(tree(&rows, &[]).iter().all(|n| n.focused));
        rows[2].agent_cli = Some(AgentCli::Codex);
        let list = tree(&rows, &[]);
        assert_eq!(list.len(), rows.len());
        assert_eq!(
            list.iter()
                .filter(|n| n.focused)
                .map(|n| (n.process.pid, n.depth))
                .collect::<Vec<_>>(),
            [(1, 0), (2, 1), (4, 2)]
        );
    }
}
