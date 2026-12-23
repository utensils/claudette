//! UsageIndicator + UsagePopover. Subscription limits and token totals
//! have their own readout, separate from the context-window estimate.
use super::*;
use crate::{
    backend::{
        Command, TurnOptions,
        usage::{
            session::{self, Active, State},
            tightest_bucket,
        },
    },
    i18n::t as tr,
    ui::primitives::{divider, truncated},
    views::usage::{Band, band, bucket_list},
};
use claudette::usage::{UsageBucket, UsageSnapshot};
use egui::{Popup, RectAlign};
use std::time::{Duration, Instant};

pub(super) fn poll(ui: &Ui, s: &mut AppState, workspace: &str, chat: &str, opts: &TurnOptions) {
    let default = s.settings.get("default_agent_backend").map(String::as_str);
    let Some(backend) = session::provider(&s.agents.backends, opts, default) else {
        s.usage.session.clear();
        return;
    };
    let active = Active {
        workspace,
        chat,
        backend,
        model: opts.model.as_deref(),
    };
    let focused = ui.input(|i| i.focused);
    if let Some(request) = s.usage.session.update(active, Instant::now(), focused) {
        s.send(Command::SessionUsage(request));
    }
    if focused {
        ui.ctx().request_repaint_after(Duration::from_secs(60));
    }
}

fn pick(snapshot: &UsageSnapshot) -> Option<&UsageBucket> {
    tightest_bucket(&snapshot.buckets).or_else(|| snapshot.buckets.first())
}

fn readout(snapshot: &UsageSnapshot) -> &str {
    pick(snapshot).map_or("—", |b| b.primary_text.as_str())
}

fn width(space: f32, label: f32) -> Option<f32> {
    // Keep attach, model and options reachable. On very narrow toolbars
    // put the same details inside More, alongside the context readout.
    let room = space - 150.;
    if room >= 16. + label {
        Some(16. + label)
    } else if room >= 18. {
        Some(18.)
    } else {
        None
    }
}

pub(super) fn indicator(
    ui: &Ui,
    state: &mut State,
    t: &ThemeTokens,
    cs: &str,
    bar: Rect,
    right: f32,
) -> Option<f32> {
    let snapshot = state.snapshot.as_ref()?;
    let bucket = pick(snapshot);
    let p = ui.painter();
    let label = p.layout_no_wrap(
        readout(snapshot).into(),
        sans(11., Weight::Regular),
        Color32::PLACEHOLDER,
    );
    let w = width(right - bar.left(), label.size().x)?;
    let rect = Rect::from_min_size(pos2(right - w, bar.center().y - 9.), vec2(w, 18.));
    let response = ui
        .interact(rect, ui.scope_id().with(("usage", cs)), Sense::CLICK)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let id = Popup::default_response_id(&response);
    if response.clicked() {
        Popup::toggle_id(ui.ctx(), id);
    }
    let open = Popup::is_id_open(ui.ctx(), id);
    let hot = response.hovered() || open;
    if hot {
        p.rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
    }
    if response.has_focus() {
        p.rect_stroke(
            rect.expand(1.),
            radius(t.radii.sm),
            Stroke::new(1., t.c.accent_primary),
            StrokeKind::Outside,
        );
    }
    let full = w >= 16. + label.size().x;
    let bar = Rect::from_min_size(
        pos2(
            if full {
                rect.left() + 4.
            } else {
                rect.center().x - 2.
            },
            rect.top() + 2.,
        ),
        vec2(4., 14.),
    );
    let track = if bucket.is_some_and(|b| b.exhausted) {
        t.c.status_stopped.gamma_multiply(0.25)
    } else {
        t.c.divider
    };
    p.rect_filled(bar, radius(2.), track);
    if let Some(b) = bucket {
        let (share, color) = if b.is_bounded {
            (
                b.utilization.clamp(0., 1.),
                match band(b.utilization) {
                    Band::Ok => t.c.data_base,
                    Band::Warn => t.c.badge_ask,
                    Band::Stop => t.c.status_stopped,
                },
            )
        } else {
            (1., t.c.data_base.gamma_multiply(0.4))
        };
        if share > 0. {
            let fill = Rect::from_min_max(
                pos2(bar.left(), bar.bottom() - bar.height() * share),
                bar.max,
            );
            p.rect_filled(fill, radius(2.), color);
        }
    }
    if full {
        p.galley(
            pos2(bar.right() + 4., rect.center().y - label.size().y / 2.),
            label,
            if hot { t.c.text_primary } else { t.c.text_dim },
        );
    }
    if open {
        popup(ui, t, snapshot, &response);
        if response.clicked() {
            state.opened();
            ui.ctx().request_repaint();
        }
    } else if response.hovered() {
        let tooltip = bucket.map_or_else(
            || {
                snapshot
                    .note
                    .as_deref()
                    .unwrap_or(&snapshot.source_label)
                    .to_string()
            },
            |b| format!("{}: {}", b.label, b.primary_text),
        );
        response.on_hover_text(tooltip);
    }
    Some(rect.left())
}

pub(super) fn overflow(ui: &mut Ui, state: &mut State, t: &ThemeTokens, cs: &str) {
    let Some(snapshot) = state.snapshot.as_ref() else {
        return;
    };
    let title = format!("{} · {}", tr("chat", "usage_caption"), readout(snapshot));
    let response = egui::CollapsingHeader::new(title)
        .id_salt(("usage-details", cs))
        .show(ui, |ui| details(ui, t, snapshot));
    if response.header_response.clicked() {
        state.opened();
    }
    ui.separator();
}

fn popup(ui: &Ui, t: &ThemeTokens, snapshot: &UsageSnapshot, resp: &Response) {
    let screen = ui.ctx().content_rect().shrink(10.);
    let w = 320f32.min(screen.width().max(64.));
    let margin = if screen.height() < 380. { 10 } else { 16 };
    let inset = 2. * margin as f32 + 2.;
    let right = resp.rect.right().max(screen.left() + w).min(screen.right());
    let anchor = resp.rect.translate(vec2(right - resp.rect.right(), 0.));
    let top = screen.top()
        + if cfg!(target_os = "macos") {
            32. / ui.ctx().zoom_factor()
        } else {
            0.
        };
    let height = (anchor.top() - 10. - top - inset).max(50.);
    Popup::from_response(resp)
        .open_memory(None)
        .anchor(anchor)
        .layout(egui::Layout::top_down(egui::Align::Min))
        .align(RectAlign::TOP_END)
        .align_alternatives(&[])
        .gap(10.)
        .width(w)
        .frame(
            Frame::NONE
                .fill(t.c.sidebar_bg)
                .stroke(Stroke::new(1., t.c.sidebar_border))
                .shadow(t.shadow_lg.to_egui())
                .corner_radius(radius(t.radii.xl))
                .inner_margin(margin),
        )
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(w - inset);
            ui.set_max_height(height);
            egui::ScrollArea::vertical()
                .id_salt(resp.id)
                .max_height(height)
                .min_scrolled_height(0.)
                .auto_shrink([false, true])
                .show(ui, |ui| details(ui, t, snapshot));
        });
}

fn details(ui: &mut Ui, t: &ThemeTokens, snapshot: &UsageSnapshot) {
    ui.spacing_mut().item_spacing.y = 0.;
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 17.), Sense::hover());
    let label = truncated(
        ui,
        tr("chat", "usage_caption"),
        mono(11., Weight::Regular),
        t.c.text_dim,
        w * 0.45,
    );
    let name = truncated(
        ui,
        &snapshot.source_label,
        mono(11., Weight::Regular),
        t.c.accent_primary,
        w - label.size().x - 8.,
    );
    let p = ui.painter();
    p.galley(
        pos2(r.left(), r.center().y - label.size().y / 2.),
        label,
        t.c.text_dim,
    );
    p.galley(
        pos2(r.right() - name.size().x, r.center().y - name.size().y / 2.),
        name,
        t.c.accent_primary,
    );
    ui.add_space(12.);
    bucket_list(
        ui,
        t,
        &snapshot.buckets,
        pick(snapshot).map(|b| b.key.as_str()),
    );
    if let Some(note) = &snapshot.note {
        divider(ui, t.c.divider);
        ui.add_space(10.);
        let mut job = egui::text::LayoutJob::single_section(
            note.clone(),
            egui::TextFormat {
                color: t.c.text_dim,
                font_id: sans(10.5, Weight::Regular),
                line_height: Some(14.7),
                ..Default::default()
            },
        );
        job.wrap.max_width = w;
        let g = ui.fonts_mut(|f| f.layout_job(job));
        let (r, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
        ui.painter().galley(r.min, g, t.c.text_dim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::agent_backend::AgentBackendKind;

    #[test]
    fn session_usage_shows_the_tightest_limit_then_the_first_local_total() {
        let mut snapshot = UsageSnapshot {
            provider_kind: AgentBackendKind::CodexNative,
            source_label: "Codex".into(),
            note: None,
            buckets: vec![],
            fetched_at_ms: 0,
        };
        let bucket = |name: &str, is_bounded, utilization| UsageBucket {
            key: name.into(),
            label: name.into(),
            primary_text: name.into(),
            secondary_text: None,
            is_bounded,
            utilization,
            exhausted: false,
        };
        assert_eq!(readout(&snapshot), "—");
        snapshot.buckets.push(bucket("chat", false, 1.));
        snapshot.buckets.push(bucket("day", false, 1.));
        assert_eq!(readout(&snapshot), "chat");
        snapshot.buckets.push(bucket("session", true, 0.2));
        snapshot.buckets.push(bucket("week", true, 0.9));
        snapshot.buckets.push(bucket("extra", true, 0.9));
        assert_eq!(readout(&snapshot), "week");
        assert_eq!(width(240., 60.), Some(76.));
        assert_eq!(width(169., 60.), Some(18.));
        assert_eq!(width(157., 60.), None);
    }
}
