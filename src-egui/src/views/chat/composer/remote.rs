//! The Remote Control group in the overflow menu.
use super::*;
use crate::chat_state::remote_control::{self, Mode, Status};
use crate::i18n::t as tr;
use crate::ui::primitives::truncated;

fn meta(mode: Mode) -> &'static str {
    tr(
        "chat",
        match mode {
            Mode::Disabled => "overflow_off",
            Mode::Armed => "overflow_remote_meta_armed",
            Mode::Pending => "overflow_remote_meta_pending",
            Mode::Starting | Mode::Stopping => "overflow_remote_meta_starting",
            Mode::Ready => "overflow_remote_meta_ready",
            Mode::Live => "overflow_remote_meta_live",
            Mode::Retrying => "overflow_remote_meta_retrying",
            Mode::Error => "overflow_remote_meta_error",
        },
    )
}

fn detail(status: &Status) -> Option<&str> {
    match status.mode {
        Mode::Armed => Some("Send your first message to start Claude Remote Control."),
        Mode::Pending => Some(tr("chat", "overflow_remote_pending_detail")),
        Mode::Starting => Some("Starting Claude Remote Control."),
        Mode::Stopping => Some("Turning off Claude Remote Control."),
        Mode::Ready | Mode::Live if status.url.is_none() => {
            Some(tr("chat", "overflow_remote_waiting_link"))
        }
        _ => match status.detail.as_deref() {
            Some("Session creation failed — see debug log") => {
                Some(tr("chat", "overflow_remote_session_failed"))
            }
            Some(text) if !text.trim().is_empty() => Some(text),
            _ if status.mode == Mode::Error => Some(tr("chat", "overflow_remote_failed")),
            _ => None,
        },
    }
}

pub(super) fn row(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, cs: &str) {
    let status = s
        .agents
        .remote_controls
        .get(cs)
        .cloned()
        .unwrap_or_default();
    let busy = matches!(status.mode, Mode::Starting | Mode::Stopping);
    let active = status.connected_process || status.mode == Mode::Armed || busy;
    let pending = status.mode == Mode::Pending;
    let ink = match status.mode {
        Mode::Error => t.c.diff_removed_text,
        _ if active || pending => t.c.accent_primary,
        _ => t.c.text_primary,
    };
    let meta = ui.painter().layout_no_wrap(
        meta(status.mode).into(),
        mono(
            Type::Micro.size(),
            if pending {
                Weight::SemiBold
            } else {
                Weight::Regular
            },
        ),
        if status.mode == Mode::Disabled {
            t.c.text_dim
        } else {
            ink
        },
    );
    // 6 px grid gap, three 26 px actions, two 4 px gaps and 8 px end padding.
    let width = ui.available_width();
    let stacked = active && width < 270.;
    let end = if active && !stacked { 100. } else { 6. };
    let max_text = (width - end - 56. - meta.size().x).max(12.);
    let title = tr("chat", "overflow_remote_title");
    let text = truncated(
        ui,
        title,
        sans(Type::Body.size(), Weight::Regular),
        ink,
        max_text,
    );
    let extra = detail(&status);
    let note = extra.map(|line| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            line.chars().take(800).collect(),
            sans(Type::Micro.size(), Weight::Regular),
            t.c.text_dim,
        );
        job.sections[0].format.line_height = Some(13.75);
        job.wrap = egui::text::TextWrapping {
            max_width: max_text,
            max_rows: 5,
            break_anywhere: false,
            overflow_character: Some('…'),
        };
        ui.fonts_mut(|f| f.layout_job(job))
    });
    let summary_height = note.as_ref().map_or(34., |g| 34.6 + g.size().y);
    let (rect, _) = ui.allocate_exact_size(
        vec2(width, summary_height + if stacked { 30. } else { 0. }),
        Sense::hover(),
    );
    let summary = Rect::from_min_size(rect.min, vec2(width - end, summary_height));
    let hit = ui.interact(
        summary,
        ui.scope_id().with(("remote-toggle", cs)),
        if active {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let p = ui.painter().with_clip_rect(rect);
    if active {
        p.rect_filled(rect, radius(t.radii.md), t.c.selected_bg);
    } else if hit.hovered() || hit.has_focus() {
        p.rect_filled(summary, radius(t.radii.md), t.c.hover_bg);
    }
    let origin = summary.min;
    icons::paint(
        &p,
        Rect::from_center_size(origin + vec2(18., 17.), Vec2::splat(14.)),
        "remote",
        if pending {
            ink.gamma_multiply(0.75)
        } else {
            ink
        },
    );
    p.galley(origin + vec2(36., 15.8 - text.size().y / 2.), text, ink);
    p.galley(
        origin
            + vec2(
                summary.width() - 10. - meta.size().x,
                15.7 - meta.size().y / 2.,
            ),
        meta,
        ink,
    );
    if let Some(note) = note {
        p.galley(origin + vec2(36., 26.6), note, t.c.text_dim);
    }
    if !active && hit.clicked() {
        remote_control::toggle(s, cs);
    }
    let hit = if active {
        hit
    } else {
        hit.on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    hit.on_hover_text(extra.unwrap_or(title));
    if !active {
        return;
    }
    let center = if stacked {
        rect.bottom() - 16.
    } else {
        rect.center().y
    };
    for (i, (glyph, key)) in [
        ("open-external", "overflow_remote_open"),
        ("copy", "overflow_remote_copy_link"),
        ("power", "overflow_remote_turn_off"),
    ]
    .into_iter()
    .enumerate()
    {
        let enabled = !busy && (i == 2 || status.url.is_some());
        let r = Rect::from_center_size(
            pos2(rect.right() - 81. + 30. * i as f32, center),
            vec2(26., 24.),
        );
        let response = ui.interact(
            r,
            ui.scope_id().with(("remote", cs, glyph)),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let hover = enabled && (response.hovered() || response.has_focus());
        let alpha = if enabled { 1. } else { 0.45 };
        p.rect_filled(
            r,
            radius(t.radii.sm),
            if hover {
                t.c.selected_bg
            } else {
                t.c.hover_bg.gamma_multiply(alpha)
            },
        );
        icons::paint(
            &p,
            Rect::from_center_size(r.center(), Vec2::splat(14.)),
            glyph,
            if hover {
                t.c.text_primary
            } else {
                t.c.text_muted.gamma_multiply(alpha)
            },
        );
        if enabled && response.clicked() {
            match (i, status.url.as_ref()) {
                (0, Some(url)) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
                (1, Some(url)) => ui.ctx().copy_text(url.clone()),
                (2, _) => remote_control::toggle(s, cs),
                _ => {}
            }
        }
        response
            .on_hover_cursor(if enabled {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Default
            })
            .on_hover_text(tr("chat", key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_control_explains_missing_links_and_cli_login_errors() {
        let mut status = Status::new(1, Mode::Ready);
        assert_eq!(
            detail(&status),
            Some(tr("chat", "overflow_remote_waiting_link"))
        );
        status.url = Some("https://example.test".into());
        assert!(detail(&status).is_none());
        status.mode = Mode::Error;
        status.detail = Some("Session creation failed — see debug log".into());
        assert_eq!(
            detail(&status),
            Some(tr("chat", "overflow_remote_session_failed"))
        );
        for icon in ["remote", "open-external", "copy", "power"] {
            assert!(icons::exists(icon));
        }
    }
}
