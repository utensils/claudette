//! Additional launch options in the composer's overflow menu.
use super::*;
use crate::backend::TurnOptions;
use crate::chat_state::remote_control;
use crate::i18n::t as tr;
use crate::ui::primitives::truncated;

// The titlebar buttons remain at macOS points while the composer zooms.
// Subtract the 8px gap, 14px frame and the native titlebar inset.
pub(super) fn menu_height(room: f32, zoom: f32, macos: bool) -> f32 {
    let inset = if macos { 37. / zoom } else { 6. };
    (room - 22. - inset).max(84.)
}

/// `.trigger`: three dots, with a badge while something in it is on.
pub(super) fn trigger(ui: &mut Ui, t: &ThemeTokens, x: f32, cy: f32, active: bool) -> Response {
    let r = Rect::from_min_size(pos2(x, cy - 14.), vec2(32., 28.));
    let resp = ui
        .interact(r, ui.scope_id().with("composer-more"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    let ink = if resp.hovered() || resp.has_focus() {
        p.rect_filled(r, radius(999.), t.c.hover_bg);
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    for i in [-6., 0., 6.] {
        let dot = Rect::from_center_size(r.center() + vec2(i, 0.), Vec2::splat(3.));
        p.rect_filled(dot, 1.5, ink);
    }
    if active {
        let at = r.right_top() + vec2(-5.5, 5.5);
        p.circle_filled(at, 4., t.c.sidebar_bg);
        p.circle_filled(at, 2.5, t.c.accent_primary);
    }
    resp
}

/// Tall effort menus must leave the last option reachable at maximum
/// zoom. Wrap the option list before falling back to vertical scrolling.
pub(super) fn reasoning_menu(
    resp: &Response,
    t: &ThemeTokens,
    compact: bool,
    body: impl FnOnce(&mut Ui, bool),
) {
    egui::Popup::menu(resp)
        .close_behavior(if compact {
            egui::PopupCloseBehavior::CloseOnClickOutside
        } else {
            egui::PopupCloseBehavior::CloseOnClick
        })
        .align(egui::RectAlign::TOP_START)
        .gap(8.)
        .frame(Menu::frame(t))
        .show(|ui| {
            let screen = ui.ctx().content_rect();
            let short = screen.height() < 420.;
            let width: f32 = if compact || short { 326. } else { 246. };
            ui.set_width(width.min((screen.width() - 42.).max(100.)));
            let height = menu_height(
                resp.rect.top() - screen.top(),
                ui.ctx().zoom_factor(),
                cfg!(target_os = "macos"),
            );
            ui.set_max_height(height);
            egui::ScrollArea::vertical()
                .id_salt(resp.id)
                .max_height(height)
                .show(ui, |ui| {
                    if short {
                        ui.spacing_mut().item_spacing.y = 1.;
                        ui.spacing_mut().interact_size.y = 20.;
                    }
                    body(ui, short)
                });
        });
}

#[derive(Clone, Copy)]
pub(super) struct Menu {
    pub fast: bool,
    pub chrome: bool,
    pub active: bool,
}

impl Menu {
    pub(super) fn for_model(s: &AppState, opts: &TurnOptions, fast: bool) -> Self {
        let chrome = remote_control::supported(s, opts);
        Self {
            fast,
            chrome,
            active: (fast && opts.fast) || (chrome && opts.chrome),
        }
    }

    pub(super) fn visible(self) -> bool {
        self.chrome || self.fast || self.active
    }

    pub(super) fn frame(t: &ThemeTokens) -> Frame {
        Frame::NONE
            .inner_margin(6.)
            .fill(t.c.sidebar_bg)
            .stroke(Stroke::new(1., t.c.sidebar_border))
            .corner_radius(radius(t.radii.lg))
            .shadow(t.shadow_lg.to_egui())
    }

    pub(super) fn rows(self, ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, cs: &str) {
        if !self.visible() {
            return;
        }
        let width = (ui.ctx().content_rect().width() - 42.).clamp(100., 326.);
        ui.set_width(width);
        let blocked = s.session_running(cs) || s.agents.prompts.contains_key(cs);
        let opts = &s.composer(cs).options;
        let (fast, chrome) = (opts.fast, opts.chrome);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.scope(|ui| {
                if blocked {
                    ui.disable();
                }
                if self.fast && option(ui, t, "fast", "overflow_fast_mode", fast) {
                    toggle_fast(s, cs);
                    ui.close();
                }
                if self.chrome && option(ui, t, "web", "overflow_chrome", chrome) {
                    set_chrome(s, cs, !chrome);
                    ui.close();
                }
            });
            if !crate::backend::remote::ids::is_remote(cs)
                && (self.chrome || s.agents.remote_controls.contains_key(cs))
            {
                super::remote::row(ui, s, t, cs);
            }
        });
    }
}

fn set_chrome(s: &mut AppState, cs: &str, enabled: bool) {
    let composer = s.composer(cs);
    composer.options.chrome = enabled;
    composer.dirty_options = true;
    s.set_setting(&format!("chrome_enabled:{cs}"), enabled.to_string());
}

fn option(ui: &mut Ui, t: &ThemeTokens, icon: &str, key: &'static str, active: bool) -> bool {
    let label = tr("chat", key);
    let flag = tr(
        "chat",
        if active {
            "overflow_on"
        } else {
            "overflow_off"
        },
    );
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    let ink = if active || response.hovered() || response.has_focus() {
        p.rect_filled(r, radius(t.radii.md), t.c.hover_bg);
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    let cy = r.center().y;
    icons::paint(
        p,
        Rect::from_center_size(pos2(r.left() + 18., cy), Vec2::splat(14.)),
        icon,
        ink,
    );
    let state = p.layout_no_wrap(
        flag.into(),
        mono(Type::Micro.size(), Weight::Regular),
        t.c.text_dim,
    );
    let x = r.right() - 10. - state.size().x;
    p.galley(pos2(x, cy - state.size().y / 2.), state, t.c.text_dim);
    let text = truncated(
        ui,
        label,
        sans(Type::Body.size(), Weight::Regular),
        ink,
        x - r.left() - 46.,
    );
    if text.elided {
        response.clone().on_hover_text(label);
    }
    p.galley(pos2(r.left() + 36., cy - text.size().y / 2.), text, ink);
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::agent_backend::AgentBackendConfig;

    #[test]
    fn remote_control_keeps_the_compact_menu_clear_of_the_window_controls() {
        for zoom in [1., 20. / 13.] {
            let room = 410. / zoom;
            assert!((room - menu_height(room, zoom, true) - 22.) * zoom >= 36.99);
            assert!((menu_height(room, zoom, false) - (room - 28.)).abs() < 0.01);
        }
    }

    #[test]
    fn haiku_exposes_chrome_without_fast_and_codex_never_inherits_its_badge() {
        let mut s = AppState::default();
        s.agents
            .backends
            .push(AgentBackendConfig::builtin_codex_native());
        s.composer("one").options.model = Some("haiku".into());
        set_chrome(&mut s, "one", true);
        let opts = TurnOptions::from_settings(&s.settings, "one");
        let menu = Menu::for_model(&s, &opts, false);
        assert!(menu.visible() && menu.chrome && !menu.fast && menu.active);
        assert!(!s.composer("two").options.chrome);
        let other = TurnOptions {
            backend_id: Some("codex".into()),
            ..opts
        };
        let menu = Menu::for_model(&s, &other, true);
        assert!(menu.visible() && !menu.chrome && !menu.active);
        assert!(!Menu::for_model(&s, &other, false).visible());
    }
}
