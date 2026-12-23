//! Native counterpart of HelpMenu's Open dev tools. Only collect geometry and
//! frame timing. Widget text, input events and file paths stay out of reports.
use crate::os::OsAction;
use crate::state::{Action, AppState};
use crate::theme::{
    ThemeTokens,
    fonts::{Type, Weight, mono},
};
use crate::ui::primitives::{Button, label, text, text_font};
use egui::{Context, Id, Rect, Stroke, StrokeKind, vec2};

#[derive(Debug, Default)]
pub struct Inspector {
    highlight: bool,
    last: Option<Rect>,
    viewport: Option<(egui::Vec2, f32)>,
    copied: bool,
}

fn renderer() -> &'static str {
    if cfg!(target_os = "macos") {
        "Metal (wgpu)"
    } else {
        "OpenGL (glow)"
    }
}

/// Leave room for the traffic lights when the native title bar overlays the content.
pub fn bounds(ctx: &Context) -> Rect {
    let mut bounds = ctx.content_rect().shrink(8.);
    if cfg!(target_os = "macos") {
        bounds.min.y += 36. / ctx.zoom_factor();
    }
    bounds
}

fn window_id() -> Id {
    Id::unique("native-developer-tools")
}

/// Collect candidate IDs first. Calling read_response from interaction_snapshot
/// would take the context lock twice.
fn hovered(ctx: &Context) -> Option<egui::Response> {
    let pointer = ctx.pointer_hover_pos()?;
    let ids = ctx.interaction_snapshot(|snap| snap.hovered.iter().copied().collect::<Vec<_>>());
    ids.into_iter()
        .filter_map(|id| ctx.read_response(id))
        .filter(|r| {
            r.layer_id.id != window_id() && r.rect.is_positive() && r.rect.contains(pointer)
        })
        .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
}

fn measurements(
    ctx: &Context,
    cpu: Option<f32>,
    last: Option<Rect>,
) -> Vec<(&'static str, String)> {
    // egui's points include the app zoom. Report window-system points
    // so a zoom change alone cannot make the window appear smaller.
    let zoom = ctx.zoom_factor();
    let size = ctx.viewport_rect().size() * zoom;
    let pixels_per_point = ctx.pixels_per_point() / zoom;
    let px = size * pixels_per_point;
    let mut lines = vec![
        (
            "Claudette",
            format!("{}  ·  {}", env!("CARGO_PKG_VERSION"), renderer()),
        ),
        (
            "Window",
            format!(
                "{:.0} × {:.0} pt  ·  {:.0} × {:.0} px",
                size.x, size.y, px.x, px.y
            ),
        ),
        (
            "Scale",
            format!("{:.0}% zoom  ·  {:.2} px/pt", zoom * 100., pixels_per_point),
        ),
        (
            "Frame",
            format!(
                "#{}  ·  {}",
                ctx.cumulative_frame_nr(),
                cpu.map(|n| format!("{:.2} ms CPU", n * 1000.))
                    .unwrap_or_else(|| "waiting".into())
            ),
        ),
    ];
    if let Some(r) = last {
        lines.push((
            "Widget",
            format!(
                "{:.1} × {:.1} pt at {:.1}, {:.1}",
                r.width() * zoom,
                r.height() * zoom,
                r.left() * zoom,
                r.top() * zoom
            ),
        ));
    }
    lines
}

pub fn show(ctx: &Context, s: &mut AppState, t: &ThemeTokens, cpu: Option<f32>) {
    let Some(inspector) = &mut s.os.devtools else {
        return;
    };
    let mut open = true;
    let mut logs = false;
    let bounds = bounds(ctx);
    let max = (bounds.size() - vec2(8., 8.)).max(vec2(150., 88.));
    let viewport = (ctx.viewport_rect().size(), ctx.zoom_factor());
    let resized = inspector.viewport.replace(viewport) != Some(viewport);
    if resized {
        inspector.last = None;
        inspector.copied = false;
    }
    let hovered = (inspector.highlight && !resized)
        .then(|| hovered(ctx))
        .flatten();
    let lines = measurements(ctx, cpu, inspector.last);
    let window = egui::Window::new(text("Developer tools", Type::Body, t.c.text_primary))
        .id(window_id())
        .open(&mut open)
        .collapsible(false)
        .min_size(vec2(275., 134.).min(max))
        .max_size(max)
        .default_size(vec2(390., 294.).min(max))
        .default_pos(bounds.right_top() + vec2(-408., 9.))
        .constrain_to(bounds)
        .vscroll(true)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 6.;
            ui.spacing_mut().interact_size.y = 18.;
            egui::Grid::new("inspector-readings")
                .num_columns(2)
                .min_row_height(17.)
                .spacing(vec2(12., 4.))
                .max_col_width((ui.available_width() - 86.).max(78.))
                .show(ui, |ui| {
                    for (key, value) in &lines {
                        label(ui, text(*key, Type::Caption, t.c.text_muted));
                        ui.label(text_font(
                            value,
                            mono(12., Weight::Regular),
                            t.c.text_primary,
                        ));
                        ui.end_row();
                    }
                });
            ui.separator();
            if ui
                .checkbox(
                    &mut inspector.highlight,
                    text("Highlight hovered widget", Type::Body, t.c.text_primary),
                )
                .changed()
            {
                inspector.last = None;
                inspector.copied = false;
            }
            ui.horizontal_wrapped(|ui| {
                if Button::new("Open logs").small().show(ui, t).clicked() {
                    logs = true;
                }
                if Button::new(if inspector.copied {
                    "Copied"
                } else {
                    "Copy report"
                })
                .small()
                .show(ui, t)
                .clicked()
                {
                    ctx.copy_text(
                        lines
                            .iter()
                            .map(|(key, value)| format!("{key}  {value}"))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                    inspector.copied = true;
                }
            });
        });
    if inspector.highlight
        && let Some(widget) = hovered
        && !window.as_ref().is_some_and(|w| {
            ctx.pointer_hover_pos()
                .is_some_and(|p| w.response.rect.contains(p))
        })
    {
        let rect = widget.rect;
        if inspector.last != Some(rect) {
            inspector.last = Some(rect);
            inspector.copied = false;
            ctx.request_repaint();
        }
        ctx.layer_painter(widget.layer_id)
            .with_clip_rect(widget.interact_rect)
            .rect_stroke(
                rect,
                3.,
                Stroke::new(1.5, t.c.accent_primary),
                StrokeKind::Inside,
            );
    }
    if !open {
        s.os.devtools = None;
    }
    if logs {
        s.act(Action::Os(OsAction::OpenLogs));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::{menu::MenuCmd, run_menu};
    use crate::theme::{self, ThemeRegistry};
    #[test]
    fn developer_tools_measure_geometry_without_including_workspace_text() {
        let ctx = Context::default();
        ctx.set_fonts(theme::fonts::definitions());
        let themes = ThemeRegistry::load();
        let t = themes.get(theme::DEFAULT_DARK);
        let mut state = AppState::default();
        state.selected_workspace.replace("sensitive-test".into());
        run_menu(&mut state, MenuCmd::DevTools, 13.);
        assert!(state.os.devtools.is_some());
        for size in [vec2(1440., 900.), vec2(468., 312.), vec2(934., 720.)] {
            state.os.devtools.as_mut().unwrap().last = Some(Rect::EVERYTHING);
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    show(ui.ctx(), &mut state, &t, Some(0.0045));
                    assert_eq!(state.os.devtools.as_ref().unwrap().last, None);
                    let report = measurements(
                        ui.ctx(),
                        Some(0.0045),
                        Some(Rect::from_min_size(egui::pos2(9., 8.), vec2(54., 23.))),
                    );
                    assert!(report.iter().all(|(_, v)| !v.contains("sensitive-test")));
                    assert!(report.iter().any(|(_, v)| v.contains("4.50 ms CPU")));
                    assert!(
                        report
                            .iter()
                            .any(|(_, v)| v.contains("54.0 × 23.0 pt at 9.0, 8.0"))
                    );
                },
            );
            out.textures_delta.clear();
        }
    }
}
