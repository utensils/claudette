//! Provider cards (Claude, other accounts, usage buckets): name and plan badge, last
//! reading time, one bar per limit window and Claude's extra usage.

use claudette::usage::{ExtraUsage, UsageBucket};
use egui::{Align, Color32, Frame, Layout, Margin, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::backend::Command;
use crate::backend::usage::{ProviderUsage, UsageMeta, UsageProvider};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{radius, truncated};

const NS: &str = "settings";
/// Extra Usage → Manage / Enable.
pub const CLAUDE_USAGE_URL: &str = "https://claude.ai/settings/usage";

/// `usageBandColor` thresholds on the fraction used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Ok,
    Warn,
    Stop,
}

pub fn band(fraction: f32) -> Band {
    if fraction >= 0.85 {
        Band::Stop
    } else if fraction >= 0.6 {
        Band::Warn
    } else {
        Band::Ok
    }
}

/// A bucket's bar: `(fill fraction, faded)`. Unbounded buckets are a
/// full, faded throughput bar.
pub fn bar_fill(b: &UsageBucket) -> (f32, bool) {
    if b.is_bounded {
        (b.utilization.clamp(0.0, 1.0), false)
    } else {
        (1.0, true)
    }
}

/// The extra-usage "Monthly spend" row: credits are in cents.
pub fn extra_bucket(extra: &ExtraUsage) -> UsageBucket {
    let has_limit = extra.monthly_limit.is_some();
    let used = extra.used_credits.unwrap_or(0.0) / 100.0;
    let pct = extra.utilization.unwrap_or(0.0);
    let primary = match extra.monthly_limit {
        Some(limit) => format!("${used:.2} / ${:.2}", limit / 100.0),
        None => format!("${used:.2}{}", tr(NS, "usage_unlimited")),
    };
    UsageBucket {
        key: "extra_usage".into(),
        label: tr(NS, "usage_monthly_spend").into(),
        utilization: if has_limit { (pct / 100.0) as f32 } else { 0.0 },
        primary_text: primary,
        secondary_text: None,
        is_bounded: has_limit,
        exhausted: has_limit && pct >= 100.0,
    }
}

/// Local `HH:MM`.
pub fn usage_time(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(String::new, |d| d.format("%H:%M").to_string())
}

fn band_colors(t: &ThemeTokens, b: Band) -> (Color32, Color32) {
    // The usage bucket list uses accent for details, unlike the compact
    // indicator and dashboard which start at the neutral data color.
    match b {
        Band::Ok => (t.c.accent_primary, t.c.accent_primary),
        Band::Warn => (t.c.badge_ask, t.c.badge_ask),
        Band::Stop => (t.c.status_stopped, t.c.status_stopped),
    }
}

/// One provider's card.
pub fn card(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, provider: UsageProvider) {
    let reading = s.usage.reading(provider);
    Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(t.radii.lg))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let (meta, fetched) = match &reading {
                ProviderUsage::Ready {
                    meta,
                    fetched_at_ms,
                    ..
                } => (Some(meta.clone()), *fetched_at_ms),
                _ => (None, 0),
            };
            header(ui, t, provider, meta.as_ref(), fetched);
            ui.add_space(8.0);
            match reading {
                ProviderUsage::Reading => status(ui, t, tr(NS, "usage_loading")),
                ProviderUsage::Message {
                    text,
                    sign_in,
                    retry,
                } => {
                    // Signed out, the sign-in panel says it all.
                    if sign_in && provider == UsageProvider::Claude {
                        sign_in_panel(ui, s, t, &text);
                        return;
                    }
                    status(ui, t, &text);
                    // A failed Claude read can be retried; "nothing to
                    // report" and environment credentials cannot.
                    if provider == UsageProvider::Claude && retry {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if refresh_button(ui, t, tr("common", "retry")).clicked() {
                                s.send(Command::LoadUsage { force: false });
                            }
                        });
                        ui.add_space(8.0);
                    }
                }
                ProviderUsage::Ready { buckets, meta, .. } => {
                    if buckets.is_empty() && meta.extra.is_none() {
                        status(ui, t, provider.unavailable());
                    }
                    bucket_list(ui, t, &buckets, None);
                    if let Some(extra) = &meta.extra {
                        extra_section(ui, s, t, extra);
                    }
                    if let Some(note) = &meta.note {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(note)
                                    .font(sans(11.0, Weight::Regular))
                                    .color(t.c.text_dim),
                            )
                            .wrap(),
                        );
                    }
                }
            }
        });
}

/// The chat's sign-in panel, for the default account.
fn sign_in_panel(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, error: &str) {
    use crate::chat_state::sign_in::Provider;
    use crate::views::chat::{SignInAct, sign_in_card};
    use crate::views::settings::sections::agents as login;
    let state = s.settings_ui.agents.net.login(Provider::Claude, None);
    let mut retry = false;
    let act = sign_in_card(
        ui,
        t,
        Provider::Claude,
        Some(error),
        "usage",
        state,
        Some(&mut retry),
    );
    if retry {
        s.send(Command::LoadUsage { force: false });
    }
    match act {
        Some(SignInAct::Start(..)) => login::login_default(s),
        Some(SignInAct::Cancel(_)) => login::cancel_default(s),
        Some(SignInAct::Code(code)) => login::submit_code(s, code),
        None => {}
    }
}

/// Name + plan badge | "Last updated HH:MM".
fn header(
    ui: &mut Ui,
    t: &ThemeTokens,
    provider: UsageProvider,
    meta: Option<&UsageMeta>,
    fetched_at_ms: i64,
) {
    let w = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    let p = ui.painter().clone();
    let mut right = row.right();
    if fetched_at_ms > 0 {
        let label = tf(
            NS,
            "usage_last_updated",
            &[("time", &usage_time(fetched_at_ms))],
        );
        let g = p.layout_no_wrap(label, sans(11.0, Weight::Regular), t.c.text_dim);
        right -= g.size().x;
        p.galley(
            pos2(right, row.center().y - g.size().y / 2.0),
            g,
            t.c.text_dim,
        );
        right -= 8.0;
    }
    let name = truncated(
        ui,
        provider.label(),
        sans(14.0, Weight::SemiBold),
        t.c.text_primary,
        right - row.left(),
    );
    let mut x = row.left() + name.size().x + 8.0;
    p.galley(
        pos2(row.left(), row.center().y - name.size().y / 2.0),
        name,
        t.c.text_primary,
    );
    let Some(plan) = meta.and_then(|m| m.plan.as_deref()) else {
        return;
    };
    // 2×8 padding, radius sm, accent wash, 11px semibold
    // uppercase; the tier at 70% opacity, regular weight.
    let badge_font = sans(11.0, Weight::SemiBold);
    let pg = p.layout_no_wrap(plan.to_uppercase(), badge_font, t.c.accent_primary);
    let tg = meta.and_then(|m| m.tier.as_deref()).map(|tier| {
        p.layout_no_wrap(
            tier.to_string(),
            sans(11.0, Weight::Regular),
            t.c.accent_primary.gamma_multiply(0.7),
        )
    });
    let bw = 16.0 + pg.size().x + tg.as_ref().map_or(0.0, |g| 6.0 + g.size().x);
    if x + bw > right {
        return;
    }
    let badge = Rect::from_min_size(pos2(x, row.center().y - 9.0), vec2(bw, 18.0));
    p.rect_filled(badge, radius(t.radii.sm), t.c.accent_bg);
    p.galley(
        pos2(x + 8.0, badge.center().y - pg.size().y / 2.0),
        pg.clone(),
        t.c.accent_primary,
    );
    x += 8.0 + pg.size().x + 6.0;
    if let Some(g) = tg {
        let c = t.c.accent_primary.gamma_multiply(0.7);
        p.galley(pos2(x, badge.center().y - g.size().y / 2.0), g, c);
    }
}

/// 12px dim text, 8px vertical padding.
fn status(ui: &mut Ui, t: &ThemeTokens, text: &str) {
    ui.add_space(8.0);
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .font(sans(12.0, Weight::Regular))
                .color(t.c.text_dim),
        )
        .wrap(),
    );
    ui.add_space(8.0);
}

/// Accent text, underline on hover.
fn link(ui: &mut Ui, t: &ThemeTokens, label: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(
        label.to_string(),
        sans(12.0, Weight::Regular),
        t.c.accent_primary,
    );
    let (r, resp) = ui.allocate_exact_size(g.size(), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().hline(
            r.x_range(),
            r.bottom() - 1.0,
            Stroke::new(1.0, t.c.accent_primary),
        );
    }
    ui.painter().galley(r.min, g, t.c.accent_primary);
    resp
}

/// 4×10 padding, `--hover-bg` fill, `--divider` border,
/// 14px refresh glyph 6px before the label.
pub fn refresh_button(ui: &mut Ui, t: &ThemeTokens, label: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(
        label.to_string(),
        sans(12.0, Weight::Regular),
        t.c.text_primary,
    );
    let size = vec2(10.0 + 14.0 + 6.0 + g.size().x + 10.0, 26.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect(
        r,
        radius(t.radii.md),
        t.c.hover_bg,
        Stroke::new(
            1.0,
            if hovered {
                t.c.sidebar_border
            } else {
                t.c.divider
            },
        ),
        egui::StrokeKind::Inside,
    );
    icons::paint(
        p,
        Rect::from_min_size(pos2(r.left() + 10.0, r.center().y - 7.0), vec2(14.0, 14.0)),
        "refresh",
        t.c.text_primary,
    );
    p.galley(
        pos2(r.left() + 30.0, r.center().y - g.size().y / 2.0),
        g,
        t.c.text_primary,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rows 12px apart with a 12px tail.
pub(crate) fn bucket_list(
    ui: &mut Ui,
    t: &ThemeTokens,
    buckets: &[UsageBucket],
    active: Option<&str>,
) {
    if buckets.is_empty() {
        return;
    }
    for (i, b) in buckets.iter().enumerate() {
        if i > 0 {
            ui.add_space(12.0);
        }
        bucket_row(ui, t, b, active == Some(&b.key));
    }
    ui.add_space(12.0);
}

/// 8×10 padding; label | mono readout, a 4px bar, the reset line.
fn bucket_row(ui: &mut Ui, t: &ThemeTokens, b: &UsageBucket, active: bool) {
    let w = ui.available_width();
    let reset_h = if b.secondary_text.is_some() {
        4.0 + 16.275
    } else {
        0.0
    };
    let h = 9.0 + 18.6 + 4.0 + 4.0 + reset_h + 9.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter().clone();
    if active {
        p.rect(
            rect,
            radius(t.radii.md),
            t.c.hover_bg,
            Stroke::new(1., t.c.sidebar_border),
            egui::StrokeKind::Inside,
        );
    }
    let inner = rect.shrink2(vec2(11.0, 9.0));
    let (fill_frac, faded) = bar_fill(b);
    let (fill, readout) = if faded {
        (t.c.accent_primary.gamma_multiply(0.25), t.c.accent_primary)
    } else {
        band_colors(t, band(fill_frac))
    };
    let pct = truncated(
        ui,
        &b.primary_text,
        mono(12.0, Weight::Regular),
        readout,
        inner.width() * 0.65,
    );
    p.galley(
        pos2(
            inner.right() - pct.size().x,
            inner.top() + (18.6 - pct.size().y) / 2.0,
        ),
        pct.clone(),
        readout,
    );
    let label = truncated(
        ui,
        &b.label,
        sans(12.0, Weight::Regular),
        t.c.text_primary,
        inner.width() - pct.size().x - 8.0,
    );
    p.galley(
        pos2(inner.left(), inner.top() + (18.6 - label.size().y) / 2.0),
        label,
        t.c.text_primary,
    );
    let track = Rect::from_min_size(
        pos2(inner.left(), inner.top() + 22.6),
        vec2(inner.width(), 4.0),
    );
    p.rect_filled(track, radius(2.0), t.c.divider);
    if fill_frac > 0.0 {
        p.rect_filled(
            Rect::from_min_size(track.min, vec2(track.width() * fill_frac, 4.0)),
            radius(2.0),
            fill,
        );
    }
    if let Some(sec) = &b.secondary_text {
        let g = truncated(
            ui,
            sec,
            mono(10.5, Weight::Regular),
            t.c.text_dim,
            inner.width(),
        );
        p.galley(pos2(inner.left(), track.bottom() + 4.0), g, t.c.text_dim);
    }
}

/// The extra usage section.
fn extra_section(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, extra: &ExtraUsage) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(tr(NS, "usage_extra_title"))
                .font(sans(12.0, Weight::Medium))
                .color(t.c.text_primary),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let key = if extra.is_enabled {
                "usage_extra_manage"
            } else {
                "usage_extra_enable"
            };
            if link(ui, t, tr(NS, key)).clicked() {
                s.act(Action::OpenUrl(CLAUDE_USAGE_URL.into()));
            }
        });
    });
    ui.add_space(8.0);
    if extra.is_enabled {
        bucket_list(ui, t, &[extra_bucket(extra)], None);
    } else {
        ui.add(
            egui::Label::new(
                egui::RichText::new(tr(NS, "usage_extra_not_enabled_hint"))
                    .font(sans(11.0, Weight::Regular))
                    .color(t.c.text_dim),
            )
            .wrap(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_follow_used_fraction() {
        assert_eq!(band(0.1), Band::Ok);
        assert_eq!(band(0.6), Band::Warn);
        assert_eq!(band(0.84), Band::Warn);
        assert_eq!(band(0.85), Band::Stop);
        let mut b = UsageBucket {
            key: "k".into(),
            label: "l".into(),
            utilization: 1.4,
            primary_text: String::new(),
            secondary_text: None,
            is_bounded: true,
            exhausted: true,
        };
        assert_eq!(bar_fill(&b), (1.0, false));
        b.is_bounded = false;
        assert_eq!(bar_fill(&b), (1.0, true));
    }

    #[test]
    fn extra_usage_reads_cents_as_dollars() {
        let capped = extra_bucket(&ExtraUsage {
            is_enabled: true,
            monthly_limit: Some(5000.0),
            used_credits: Some(1234.0),
            utilization: Some(24.68),
        });
        assert_eq!(capped.primary_text, "$12.34 / $50.00");
        assert!(capped.is_bounded && !capped.exhausted);
        assert!((capped.utilization - 0.2468).abs() < 1e-6);
        let open = extra_bucket(&ExtraUsage {
            is_enabled: true,
            monthly_limit: None,
            used_credits: Some(50.0),
            utilization: None,
        });
        assert_eq!(open.primary_text, "$0.50 (unlimited)");
        assert!(!open.is_bounded && open.utilization == 0.0);
        assert_eq!(open.label, "Monthly spend");
    }

    #[test]
    fn a_signed_out_card_is_one_sign_in_panel_with_its_error_and_retry() {
        use crate::views::settings::sections::agents::Login;

        let mut s = AppState::default();
        s.usage.apply(
            UsageProvider::Claude,
            ProviderUsage::Message {
                text: "Token refresh failed (401)".into(),
                sign_in: true,
                retry: true,
            },
        );
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let drawn = |s: &mut AppState| {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                card(ui, s, &t, UsageProvider::Claude);
            });
            out.textures_delta.clear();
            fn walk(shape: &egui::Shape, into: &mut Vec<String>) {
                match shape {
                    egui::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                    _ => {}
                }
            }
            let mut found = Vec::new();
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut found));
            found
        };
        let count = |lines: &[String], what: &str| lines.iter().filter(|l| *l == what).count();
        let idle = drawn(&mut s);
        for wanted in [
            tr(NS, "auth_panel_desc"),
            "Token refresh failed (401)",
            tr("common", "retry"),
        ] {
            assert_eq!(count(&idle, wanted), 1, "{wanted}: {idle:?}");
        }
        let key = Default::default();
        let auth = s.settings_ui.agents.net.auth.entry(key).or_default();
        auth.login = Login::Running { manual_url: None };
        let running = drawn(&mut s);
        assert_eq!(count(&running, tr("common", "retry")), 0, "{running:?}");
    }
}
