//! Dashboard metric detail modals (`components/metrics/detail/`), fed by
//! `claudette::metrics::metric_detail`: the headline, a range picker local
//! to the modal, a "split by" control, a stacked daily chart whose days
//! filter the list, share lists and a table of sessions that open on click.

mod chart;
pub mod model;
pub(crate) mod table;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use claudette::metrics::MetricsRange;
use claudette::model::MetricSplit;
use egui::{Align, Color32, Frame, Id, Layout, Margin, Rect, Sense, Stroke, Ui, UiBuilder, vec2};

use crate::backend::Command;
use crate::backend::metric_detail::{DetailResult, MetricCmd, MetricUpdate};
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::mascot::{self, MascotSize, Pose};
use crate::ui::primitives::{Button, ButtonVariant, radius};
use crate::views::dashboard::{segmented_sm, segmented_sm_width, text_width};

pub use claudette::model::MetricKind;
use model::{DetailView, Row, Tone};

const NS: &str = "dashboard";
const PENDING: &str = "—";

static NEXT_REQ: AtomicU64 = AtomicU64::new(1);

/// What the frame has for the current range and split.
#[derive(Debug, Clone)]
pub enum Load {
    Loading(Instant),
    Error,
    Ready(Box<DetailView>),
}

/// The open modal.
#[derive(Debug, Clone)]
pub struct MetricModal {
    pub kind: MetricKind,
    /// The dashboard's range when the modal opened (`None` = all time).
    pub initial_range: Option<MetricsRange>,
    pub range: Option<MetricsRange>,
    pub split: MetricSplit,
    /// The chart day the list is filtered to.
    pub day: Option<String>,
    /// The selected filter chip.
    pub filter: Option<String>,
    /// Latest request id; older answers are dropped.
    pub req: u64,
    pub load: Load,
    pub copied_at: Option<Instant>,
    /// The last Copy CSV did not reach the OS clipboard.
    pub copy_failed: bool,
    focus_close: bool,
}

impl MetricModal {
    pub fn new(kind: MetricKind, range: MetricsRange) -> Self {
        Self {
            kind,
            initial_range: Some(range),
            range: Some(range),
            split: model::split_options(kind)[0].0,
            day: None,
            filter: None,
            req: 0,
            load: Load::Loading(Instant::now()),
            copied_at: None,
            copy_failed: false,
            focus_close: true,
        }
    }

    /// The read for the current range and split; resets day and filter.
    pub fn request(&mut self) -> Command {
        self.req = NEXT_REQ.fetch_add(1, Ordering::Relaxed);
        self.load = Load::Loading(Instant::now());
        self.copied_at = None;
        self.copy_failed = false;
        self.day = None;
        self.filter = None;
        Command::Metrics(MetricCmd::Load {
            req: self.req,
            kind: self.kind,
            range: self.range,
            split: self.split,
        })
    }

    /// Apply a detail answer unless a newer request superseded it.
    pub fn apply(&mut self, req: u64, result: DetailResult) {
        if req != self.req {
            return;
        }
        self.load = match result {
            DetailResult::Ready(d) => Load::Ready(Box::new(model::detail_view(&d, self.split))),
            DetailResult::NotAvailable => Load::Ready(Box::new(model::unavailable_view(self.kind))),
            DetailResult::Failed(e) => {
                tracing::warn!(target: "claudette::egui", metric = %self.kind, error = %e, "metric detail failed");
                Load::Error
            }
        };
    }
}

/// `Action::OpenMetric`: open at the dashboard's range and read it.
pub fn open(s: &mut AppState, kind: MetricKind) {
    let mut m = MetricModal::new(kind, s.metrics_range);
    let cmd = m.request();
    s.metric_modal = Some(m);
    s.send(cmd);
}

pub fn apply_update(s: &mut AppState, u: MetricUpdate) {
    match u {
        MetricUpdate::Workspace { req, totals } => s.workspace_totals.apply(req, totals),
        MetricUpdate::Analytics {
            req,
            costs,
            totals,
            result,
        } => s.dashboard.analytics.apply(req, costs, totals, result),
        MetricUpdate::Detail { req, result } => {
            if let Some(m) = s.metric_modal.as_mut() {
                m.apply(req, result);
            }
        }
        MetricUpdate::Breakdown { req, result } => s.usage.breakdown.apply(req, result),
    }
}

/// The open modal for the debug server's `state` (null when closed).
pub fn debug_json(s: &AppState) -> serde_json::Value {
    let Some(m) = &s.metric_modal else {
        return serde_json::Value::Null;
    };
    let (status, rows, days) = match &m.load {
        Load::Loading(_) => ("loading", 0, 0),
        Load::Error => ("error", 0, 0),
        Load::Ready(v) if v.unavailable.is_some() => ("unavailable", 0, 0),
        Load::Ready(v) => ("ready", v.rows.len(), v.days.len()),
    };
    serde_json::json!({
        "kind": m.kind.as_str(),
        "range": m.range,
        "split": m.split.as_str(),
        "status": status,
        "rows": rows,
        "days": days,
        "day": m.day,
    })
}

fn tone_color(t: &ThemeTokens, tone: Tone) -> Color32 {
    match tone {
        Tone::Normal => t.c.text_primary,
        Tone::Muted => t.c.text_muted,
        Tone::Added => t.c.diff_added_text,
        Tone::Removed => t.c.diff_removed_text,
    }
}

/// What the body asked for this frame.
#[derive(Default)]
struct Out {
    close: bool,
    reload: bool,
    open: Option<(String, String)>,
    copy: Option<String>,
}

/// Overlay pass: draw `s.metric_modal` when set.
pub fn show(ctx: &egui::Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(mut m) = s.metric_modal.take() else {
        return;
    };
    let mut out = Out::default();
    let screen = ctx.content_rect();
    // `div.card { width: 880px; max-width: 94vw; max-height: 88vh }`.
    let width = 880.0_f32.min(screen.width() * 0.94);
    let max_h = screen.height() * 0.88;
    let headline = model::headline(m.kind, s.metrics.as_ref());
    // Lent to the body for the frame, so its rows are borrowed, not cloned.
    let load = std::mem::replace(&mut m.load, Load::Error);
    let id = Id::unique("metric-detail-modal");
    let modal = crate::ui::modal::new(id)
        .area(crate::ui::modal::area(id).default_size(vec2(width, max_h)))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(
            Frame::NONE
                .fill(t.c.app_bg)
                .stroke(Stroke::new(1.0, t.c.sidebar_border))
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            // Area retains its previous size across a monitor or zoom change.
            ui.set_max_height(max_h);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            // `.header`: padding 16 20 0; `.title`: fs-lg semibold.
            Frame::NONE
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 16,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(model::title(m.kind))
                            .font(sans(16.0, Weight::SemiBold))
                            .line_height(Some(22.4))
                            .color(t.c.text_primary),
                    );
                });
            egui::ScrollArea::vertical()
                // A new request opens at the controls. Day and chip filters
                // stay within the same list and preserve its scroll position.
                .id_salt(("metric-detail-body", m.req))
                .max_height(ui.available_height())
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    Frame::NONE
                        .inner_margin(Margin {
                            left: 20,
                            right: 20,
                            top: 16,
                            bottom: 20,
                        })
                        .show(ui, |ui| {
                            ui.set_width(width - 40.0);
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            body(ui, t, &mut m, &load, &headline, &mut out);
                        });
                });
        });
    m.load = load;
    if modal.should_close() {
        out.close = true;
    }
    if let Some(csv) = out.copy {
        let copied = crate::os::clipboard::copy(ctx, &csv);
        m.copied_at = copied.then(Instant::now);
        m.copy_failed = !copied;
    }
    if let Some((workspace_id, chat_session_id)) = out.open {
        // A row opens its session; the modal closes behind it.
        crate::chat_state::launch::open(s, workspace_id, chat_session_id);
        return;
    }
    if out.close {
        if s.view == crate::state::View::Dashboard {
            crate::views::dashboard::stats::focus_on_return(ctx, m.kind);
        }
        return;
    }
    if out.reload {
        let cmd = m.request();
        s.send(cmd);
    }
    s.metric_modal = Some(m);
}

/// The headline for the current range: the loaded figure, else the
/// dashboard's (only at the range it describes), else a dash.
fn head_figures(
    m: &MetricModal,
    load: &Load,
    dash: &((String, Tone), Vec<(String, Tone)>),
) -> ((String, Tone), Vec<(String, Tone)>) {
    let at_initial = m.range == m.initial_range;
    let data = match load {
        Load::Ready(v) => Some(v),
        _ => None,
    };
    let value = data
        .and_then(|v| v.value.clone())
        .or_else(|| at_initial.then(|| dash.0.clone()))
        .unwrap_or((PENDING.into(), Tone::Normal));
    let mut context = data
        .and_then(|v| v.context.clone())
        .or_else(|| at_initial.then(|| dash.1.clone()))
        .unwrap_or_default();
    context.truncate(2);
    (value, context)
}

fn body(
    ui: &mut Ui,
    t: &ThemeTokens,
    m: &mut MetricModal,
    load: &Load,
    dash: &((String, Tone), Vec<(String, Tone)>),
    out: &mut Out,
) {
    let w = ui.available_width();
    let (value, context) = head_figures(m, load, dash);
    let view: Option<&DetailView> = match load {
        Load::Ready(v) => Some(v),
        _ => None,
    };
    let rows: Vec<&Row> = view.map_or_else(Vec::new, |v| {
        model::filtered_rows(&v.rows, m.day.as_deref(), m.filter.as_deref())
    });
    let shown = view.map_or_else(Vec::new, |v| model::visible_columns(&v.columns, &rows));

    // Measure the headline at its natural width. Like the wrapping flex
    // row in MetricDetailFrame, move the actions as a group when they
    // would otherwise squeeze the headline into a thin column.
    let top = ui.cursor().min;
    let mut left = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(top, vec2(w, f32::INFINITY)))
            .layout(Layout::top_down(Align::Min)),
    );
    left.spacing_mut().item_spacing.y = 4.0;
    left.label(
        egui::RichText::new(&value.0)
            .font(Type::Metric.font())
            .line_height(Some(Type::Metric.line_height()))
            .color(tone_color(t, value.1)),
    );
    for (line, tone) in &context {
        let color = tone_color(t, *tone);
        let font = if matches!(tone, Tone::Added | Tone::Removed) {
            mono(Type::Caption.size(), Weight::Regular)
        } else {
            sans(Type::Caption.size(), Weight::Regular)
        };
        let line = egui::RichText::new(line)
            .font(font)
            .line_height(Some(Type::Caption.line_height()))
            .color(color);
        left.add(egui::Label::new(line).wrap());
    }
    if m.copy_failed {
        let line = egui::RichText::new(tr(NS, "detail_copy_failed"))
            .font(sans(Type::Caption.size(), Weight::Regular))
            .color(t.c.status_stopped);
        left.add(egui::Label::new(line).wrap());
    }
    let copied = m
        .copied_at
        .and_then(|at| Duration::from_millis(1500).checked_sub(at.elapsed()));
    let (copy_label, copy_icon) = if let Some(remaining) = copied {
        ui.ctx().request_repaint_after(remaining);
        (tr(NS, "detail_copied"), "check")
    } else {
        (tr(NS, "detail_copy_csv"), "copy")
    };
    let ranges = model::ranges();
    // Small copy button (2 x 8 padding, 14 icon, 4 gap), close, two gaps.
    let controls_w = segmented_sm_width(ui, &ranges)
        + 34.
        + text_width(ui, copy_label, Type::Caption.font())
        + 30.
        + 16.;
    let beside = left.min_rect().width() + 16. + controls_w <= w;
    let origin = if beside {
        top + vec2(w - controls_w, 0.)
    } else {
        egui::pos2(top.x, left.min_rect().bottom() + 16.)
    };
    let mut actions = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(origin, vec2(top.x + w - origin.x, 28.)))
            // Beside the headline the group stays one row; a rounding
            // short fall must not drop the close button under it.
            .layout(Layout::left_to_right(Align::Center).with_main_wrap(!beside)),
    );
    actions.spacing_mut().item_spacing = vec2(8., 8.);
    let mut range = m.range;
    if segmented_sm(&mut actions, t, &mut range, &ranges).changed() {
        m.range = range;
        out.reload = true;
    }
    if Button::new(copy_label)
        .small()
        .variant(ButtonVariant::Secondary)
        .icon(copy_icon)
        .enabled(!rows.is_empty())
        .show(&mut actions, t)
        .clicked()
        && let Some(v) = view
    {
        out.copy = Some(model::to_csv(&v.columns, &shown, &rows));
    }
    let close = Button::ghost("")
        .small()
        .icon("close")
        .show(&mut actions, t)
        .on_hover_text(tr(NS, "detail_close"));
    if !ui.is_sizing_pass() && std::mem::take(&mut m.focus_close) {
        close.request_focus();
    }
    out.close |= close.clicked();
    let bottom = left.min_rect().bottom().max(actions.min_rect().bottom());
    ui.allocate_rect(
        Rect::from_min_size(top, vec2(w, bottom - top.y)),
        Sense::hover(),
    );
    ui.add_space(16.0);

    let options = model::split_options(m.kind);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12., 8.);
        // As tall as the segmented control, so the label centres on it.
        ui.set_row_height(28.);
        ui.label(
            egui::RichText::new(tr(NS, "detail_split_by"))
                .font(Type::Caption.font())
                .color(t.c.text_muted),
        );
        let mut split = m.split;
        if segmented_sm(ui, t, &mut split, &options).changed() {
            m.split = split;
            out.reload = true;
        }
        if view.is_some_and(|v| !v.days.is_empty()) {
            let hint = tr(NS, "detail_day_hint");
            let font = sans(Type::Caption.size(), Weight::Regular);
            // A wrapping row reports the full line width from available_width.
            // Leave one point for pixel snapping on fractional Retina scales.
            let space = ui.available_size_before_wrap().x - text_width(ui, hint, font.clone()) - 1.;
            if space > 0. {
                ui.add_space(space);
            }
            ui.add(
                egui::Label::new(egui::RichText::new(hint).font(font).color(t.c.text_muted))
                    .extend(),
            );
        }
    });
    ui.add_space(16.0);

    // ---- chart slot (min-height 220, centred)
    let slot_top = ui.cursor().min.y;
    match (load, view) {
        (Load::Loading(started), _) => {
            let elapsed = started.elapsed();
            ui.ctx().request_repaint_after(Duration::from_millis(
                1000 - (elapsed.as_millis() % 1000) as u64,
            ));
            let mut label = tr("common", "loading_label").to_owned();
            if elapsed.as_secs() > 0 {
                label.push(' ');
                label.push_str(&crate::format::format_elapsed(elapsed.as_secs()));
            }
            mascot_state(ui, t, Pose::Working, &label);
        }
        (Load::Error, _) => {
            centered_note(ui, t, tr(NS, "detail_error"));
        }
        (_, Some(v)) if v.unavailable.is_some() => {
            let msg = v.unavailable.unwrap_or_default();
            mascot_state(ui, t, Pose::Idle, msg);
        }
        (_, Some(v)) if v.days.is_empty() => {
            mascot_state(ui, t, Pose::Idle, tr(NS, "detail_empty"));
        }
        (_, Some(v)) => {
            let title = tf(
                NS,
                "detail_chart_title",
                &[("metric", &model::title(m.kind))],
            );
            if let Some(d) = chart::stacked_bars(ui, t, v, m.day.as_deref(), &title) {
                m.day = if m.day.as_deref() == Some(d.as_str()) {
                    None
                } else {
                    Some(d)
                };
            }
        }
        _ => {}
    }
    let used = ui.cursor().min.y - slot_top;
    if used < 220.0 {
        ui.add_space(220.0 - used);
    }

    let Some(v) = view else {
        return;
    };
    if let Some(list) = &v.before {
        ui.add_space(16.0);
        chart::share_list(ui, t, list);
    }
    if v.unavailable.is_none() {
        ui.add_space(16.0);
        table::table(ui, t, m, v, &rows, &shown, out);
    }
    if let Some(list) = &v.after {
        ui.add_space(16.0);
        chart::share_list(ui, t, list);
    }
}

/// Center the whole mascot and 36ch caption in the 220px chart slot.
fn mascot_state(ui: &mut Ui, t: &ThemeTokens, pose: Pose, message: &str) {
    let width = ui
        .available_width()
        .min(text_width(ui, "0", Type::Body.font()) * 36.);
    let mut job =
        egui::text::LayoutJob::simple(message.into(), Type::Body.font(), t.c.text_muted, width);
    job.sections[0].format.line_height = Some(Type::Body.line_height());
    job.halign = Align::Center;
    let text = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let h = 16. + MascotSize::S48.height() + 12. + text.size().y + 12.;
    ui.add_space(16. + ((220. - h) * 0.5).max(0.));
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        mascot::mascot(ui, pose, MascotSize::S48, t);
        let (rect, _) = ui.allocate_exact_size(text.size(), Sense::hover());
        ui.painter()
            .galley(rect.min - text.rect.min.to_vec2(), text, t.c.text_muted);
    });
    ui.add_space(12.);
}

fn centered_note(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(100.0);
    ui.label(
        egui::RichText::new(s)
            .font(sans(Type::Caption.size(), Weight::Regular))
            .color(t.c.text_muted),
    );
}
