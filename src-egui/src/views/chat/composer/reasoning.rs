//! The split pill (thinking, traces, effort) and the one
//! menu all three parts open.
use super::*;
use crate::i18n::t as tr;
use crate::ui::primitives::truncated;
use crate::views::chat::model_picker::{PickerModel, effort_label, efforts};

/// `reasoningVariantForModel`: whose reasoning the pill controls.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Variant {
    Claude,
    Codex,
    Antigravity,
}

impl Variant {
    pub(super) fn of(model: Option<&PickerModel>) -> Self {
        match model.map(|m| m.group.as_str()) {
            Some("Codex") => Self::Codex,
            Some("Antigravity") => Self::Antigravity,
            _ => Self::Claude,
        }
    }
}

/// `getReasoningLevels`: only Claude has "auto".
fn levels(model: Option<&PickerModel>) -> Vec<&'static str> {
    let own = efforts(model);
    let auto = !own.is_empty() && Variant::of(model) == Variant::Claude;
    auto.then_some("auto")
        .into_iter()
        .chain(own.iter().copied())
        .collect()
}

/// `normalizeReasoningLevel`.
pub(super) fn normalized(model: Option<&PickerModel>, value: Option<&str>) -> &'static str {
    let variant = Variant::of(model);
    let claude = variant == Variant::Claude;
    let value = match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some("max") if variant == Variant::Antigravity => "xhigh",
        Some(v) if claude || !matches!(v, "auto" | "default") => v,
        None if claude => "auto",
        _ => "high",
    };
    let known = levels(model).into_iter().find(|l| *l == value);
    known.unwrap_or(match value {
        "max" | "xhigh" => "high",
        _ if claude => "auto",
        _ => "high",
    })
}

/// What the pill and its menu show.
pub(super) struct Reasoning {
    variant: Variant,
    thinking: bool,
    trace: bool,
    /// The level in use and every choice; none when the model has no effort.
    level: &'static str,
    levels: Vec<&'static str>,
}

impl Reasoning {
    pub(super) fn new(model: Option<&PickerModel>, thinking: bool, trace: bool) -> Self {
        Self {
            variant: Variant::of(model),
            thinking,
            trace,
            level: "auto",
            levels: levels(model),
        }
    }

    pub(super) fn effort(mut self, model: Option<&PickerModel>, value: Option<&str>) -> Self {
        self.level = normalized(model, value);
        self
    }

    fn codex(&self) -> bool {
        self.variant == Variant::Codex
    }

    fn key(&self, claude: &'static str, codex: &'static str) -> &'static str {
        tr("chat", if self.codex() { codex } else { claude })
    }

    fn title(&self) -> &'static str {
        self.key("thinking_chip", "codex_reasoning_chip")
    }

    pub(super) fn tip(&self) -> &'static str {
        self.key("reasoning_settings", "codex_reasoning_settings")
    }

    /// Other providers decide on their own; the pill then follows the traces.
    fn active(&self) -> bool {
        match self.variant {
            Variant::Claude => self.thinking,
            _ => self.trace,
        }
    }

    /// Shorten the summary before clipping the controls when the sidebars
    /// are wide.
    pub(super) fn pill(
        &self,
        ui: &mut Ui,
        t: &ThemeTokens,
        x: f32,
        right: f32,
        cy: f32,
    ) -> Response {
        let active = self.active();
        let rest = if active {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        let layout = |text: String, font| {
            ui.painter()
                .layout_no_wrap(text, font, Color32::PLACEHOLDER)
        };
        let heading = layout(
            self.title().into(),
            sans(Type::Caption.size(), Weight::Medium),
        );
        let level = (!self.levels.is_empty()).then(|| {
            layout(
                effort_label(self.level).to_lowercase(),
                mono(Type::Micro.size(), Weight::Medium),
            )
        });
        // A 1px border around segments padded by 10 with 1px between them.
        let space = right - x;
        let eye = 1. + 34.;
        let effort = level.as_ref().map_or(0., |g| 1. + 39. + g.size().x);
        let base = 2. + 34. + eye + effort;
        let full = base + 5. + heading.size().x;
        let width = [full, base, 2. + 34. + eye]
            .into_iter()
            .find(|w| space >= *w)
            .unwrap_or(36.);
        let rect = Rect::from_min_size(pos2(x, cy - 14.), vec2(width, 28.));
        let resp = ui
            .interact(rect, ui.scope_id().with("reasoning"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let p = ui.painter();
        let (fill, stroke) = if active {
            (t.c.hover_bg, Stroke::NONE)
        } else {
            (Color32::TRANSPARENT, Stroke::new(1., t.c.border_subtle))
        };
        p.rect(rect, radius(999.), fill, stroke, StrokeKind::Inside);
        // Each part lights up on its own.
        let pointer = resp.hover_pos();
        let ink = |from: f32, to: f32| match pointer {
            Some(at) if at.x >= from && at.x < to => t.c.text_primary,
            _ => rest,
        };
        let glyph = |x: f32, name, color| {
            let r = Rect::from_min_size(pos2(x, cy - 7.), Vec2::splat(14.));
            icons::paint(p, r, name, color);
        };
        let divider = |x: f32| {
            let r = Rect::from_min_size(pos2(x, cy - 6.), vec2(1., 12.));
            p.rect_filled(r, 0., t.c.border_subtle);
        };
        let mut left = x + 1.;
        let mut end = left + 34.;
        if width >= full {
            end += 5. + heading.size().x;
        }
        let color = ink(x, end);
        glyph(left + 10., "thinking", color);
        if width >= full {
            let at = pos2(left + 29., cy - heading.size().y / 2.);
            p.galley(at, heading, color);
        }
        if width > 36. {
            divider(end);
            left = end + 1.;
            end = left + 34.;
            let name = if self.trace { "show" } else { "hide" };
            glyph(left + 10., name, ink(left, end));
        }
        if width >= base
            && let Some(g) = level
        {
            divider(end);
            left = end + 1.;
            let color = ink(left, rect.right());
            let w = g.size().x;
            p.galley(pos2(left + 10., cy - g.size().y / 2.), g, color);
            glyph(left + 15. + w, "chevron-down", color.gamma_multiply(0.6));
        }
        resp
    }

    /// `.dropdown`: the toggles keep it open, a level closes it.
    pub(super) fn rows(
        &self,
        ui: &mut Ui,
        s: &mut AppState,
        t: &ThemeTokens,
        cs: &str,
        short: bool,
    ) {
        ui.spacing_mut().item_spacing.y = 0.;
        let h = if short { 24. } else { 32. };
        label(ui, t, self.title(), short);
        if self.variant == Variant::Claude
            && row(
                ui,
                t,
                h,
                Mark::Icon("thinking"),
                self.title(),
                self.thinking,
            )
        {
            toggle_thinking(s, cs);
        }
        let traces = self.key("show_thinking", "codex_show_reasoning");
        let eye = if self.trace { "show" } else { "hide" };
        if row(ui, t, h, Mark::Icon(eye), traces, self.trace) {
            s.set_setting(&format!("show_thinking:{cs}"), (!self.trace).to_string());
        }
        if self.levels.is_empty() {
            return;
        }
        ui.add_space(6.);
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
        ui.painter().rect_filled(line, 0., t.c.sidebar_border);
        ui.add_space(6.);
        label(ui, t, self.key("effort", "codex_reasoning_effort"), short);
        for level in &self.levels {
            if row(
                ui,
                t,
                h,
                Mark::Dot,
                effort_label(level),
                *level == self.level,
            ) {
                set_effort(s, cs, (*level != "auto").then(|| level.to_string()));
                ui.close();
            }
        }
    }
}

/// `.sectionLabel`.
fn label(ui: &mut Ui, t: &ThemeTokens, text: &str, short: bool) {
    let h = if short { 20. } else { 29. };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let font = mono(Type::Micro.size(), Weight::Regular);
    let g = ui.painter().layout_no_wrap(text.into(), font, t.c.text_dim);
    let y = r.bottom() - 4. - 8.5 - g.size().y / 2.;
    ui.painter()
        .galley(pos2(r.left() + 10., y), g, t.c.text_dim);
}

enum Mark {
    Icon(&'static str),
    /// A level: marked with a tick instead of on/off.
    Dot,
}

/// `.menuItem`: a mark, the label and its state.
fn row(ui: &mut Ui, t: &ThemeTokens, h: f32, mark: Mark, text: &str, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let p = ui.painter();
    if on || resp.hovered() || resp.has_focus() {
        p.rect_filled(r, radius(t.radii.md), t.c.hover_bg);
    }
    let ink = if on { t.c.text_primary } else { t.c.text_muted };
    let cy = r.center().y;
    let (x, state) = match mark {
        Mark::Icon(name) => {
            let at = Rect::from_center_size(pos2(r.left() + 18., cy), Vec2::splat(14.));
            icons::paint(p, at, name, ink);
            (36., if on { "on" } else { "off" })
        }
        Mark::Dot => {
            let color = if on { t.c.text_primary } else { t.c.text_dim };
            p.circle_filled(pos2(r.left() + 13., cy), 3., color);
            (26., if on { "✓" } else { "" })
        }
    };
    let font = mono(Type::Micro.size(), Weight::Regular);
    let state = p.layout_no_wrap(state.into(), font, t.c.text_dim);
    let end = r.right() - 10. - state.size().x;
    let font = sans(Type::Body.size(), Weight::Regular);
    let label = truncated(ui, text, font, ink, end - 3. - r.left() - x);
    p.galley(pos2(end, cy - state.size().y / 2.), state, t.c.text_dim);
    p.galley(pos2(r.left() + x, cy - label.size().y / 2.), label, ink);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::MenuItem, true, on, text));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, group: &str, effort: bool) -> PickerModel {
        let builtin = crate::claude_models::get(id);
        PickerModel {
            id: builtin.map_or(id, |m| m.id).into(),
            label: id.into(),
            group: group.into(),
            backend_id: (group != "Claude Code").then(|| group.to_lowercase()),
            legacy: false,
            caps: crate::views::chat::model_picker::Caps {
                thinking: true,
                effort,
                fast: false,
            },
            context_tokens: 200_000,
        }
    }

    #[test]
    fn only_claude_offers_auto_and_others_settle_on_high() {
        let claude = model("opus", "Claude Code", true);
        let codex = model("gpt", "Codex", true);
        let agy = model("gemini", "Antigravity", true);
        assert_eq!(levels(Some(&claude))[0], "auto");
        assert_eq!(levels(Some(&codex)), ["low", "medium", "high", "xhigh"]);
        assert_eq!(normalized(Some(&claude), None), "auto");
        assert_eq!(normalized(Some(&claude), Some("nonsense")), "auto");
        for value in [None, Some("auto"), Some("max")] {
            assert_eq!(normalized(Some(&codex), value), "high", "{value:?}");
        }
        assert_eq!(normalized(Some(&agy), Some("max")), "xhigh");
        assert_eq!(normalized(Some(&codex), Some("low")), "low");
    }

    #[test]
    fn a_model_without_effort_has_no_levels() {
        assert!(levels(Some(&model("haiku", "Claude Code", false))).is_empty());
    }
}
