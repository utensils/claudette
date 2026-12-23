//! Appearance's searchable installed-font menu.
use super::{s_t, widgets};
use crate::theme::{
    ThemeTokens,
    fonts::{self, Weight},
    system_fonts::catalog::{Family, Previews},
};
use crate::ui::primitives::{paint_focus_ring, radius, truncated};
use egui::{
    Align, Color32, Context, CursorIcon, FontId, Frame, Id, Key, Margin, Popup, Rect, RectAlign,
    Sense, Stroke, TextEdit, Ui, Vec2, pos2, vec2,
};

#[derive(Debug, Default)]
pub(super) struct Picker {
    search: String,
    focus_search: bool,
    active: Option<usize>,
    previews: Previews,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Default,
    Group(bool),
    Installed(usize),
    Custom,
}

impl Entry {
    fn selectable(self) -> bool {
        !matches!(self, Entry::Group(_))
    }
}

pub(super) enum Pick {
    Set(String),
    Custom,
}

fn entries(families: &[Family], mono: bool, query: &str) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let mut out = Vec::new();
    if query.is_empty() {
        out.push(Entry::Default);
    }
    for group in [mono, !mono] {
        let mut started = false;
        for (i, f) in families.iter().enumerate() {
            if f.mono != group || !f.lower.contains(&query) {
                continue;
            }
            if !started {
                out.push(Entry::Group(group));
                started = true;
            }
            out.push(Entry::Installed(i));
        }
    }
    if query.is_empty() {
        out.push(Entry::Custom);
    }
    out
}

fn step(rows: &[Entry], current: Option<usize>, down: bool) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let len = rows.len();
    let start = current.unwrap_or(if down { len - 1 } else { 0 });
    (1..=len)
        .map(|n| (start + if down { n } else { len - n }) % len)
        .find(|&i| rows[i].selectable())
}

fn size_and_align(ctx: &Context, button: Rect) -> (Vec2, RectAlign) {
    let screen = ctx.content_rect().shrink(8.);
    let top = screen.top()
        + if cfg!(target_os = "macos") {
            32. / ctx.zoom_factor()
        } else {
            0.
        };
    let above = button.top() - top - 4.;
    let below = screen.bottom() - button.bottom() - 4.;
    let up = below < 320. && above > below;
    let size = vec2(
        button.width().max(290.).min(screen.width().max(1.)),
        above.max(below).clamp(72., 320.),
    );
    (
        size,
        if up {
            RectAlign::TOP_END
        } else {
            RectAlign::BOTTOM_END
        },
    )
}

// A wrapped field starts at the left edge of the settings column. A
// right-aligned menu there would cover the navigation and its Back button.
fn menu_anchor(button: Rect, width: f32, column_left: f32, screen_right: f32) -> Rect {
    let right = button
        .right()
        .max((column_left + width).min(screen_right - 8.));
    button.translate(vec2(right - button.right(), 0.))
}

pub(super) struct Selection<'a> {
    pub column_left: f32,
    pub id: Id,
    pub value: &'a str,
    pub mono: bool,
    pub custom: bool,
    pub default: String,
    pub families: &'static [Family],
}

impl Selection<'_> {
    fn label(&self) -> &str {
        if !self.value.is_empty() {
            self.value
        } else if self.custom {
            s_t("font_select_custom")
        } else {
            &self.default
        }
    }
    fn font(&self, size: f32) -> FontId {
        if self.mono {
            fonts::mono(size, Weight::Regular)
        } else {
            fonts::sans(size, Weight::Regular)
        }
    }
    pub fn width(&self, ui: &Ui) -> f32 {
        (widgets::galley(ui, self.label(), self.font(13.), Color32::WHITE)
            .size()
            .x
            + 40.)
            .ceil()
            .clamp(widgets::INPUT_MIN_W, 360.)
    }
    fn trigger(&self, ui: &mut Ui, t: &ThemeTokens, width: f32, open: bool) -> egui::Response {
        let size = vec2(
            width.min(ui.available_width()).max(1.),
            if self.mono { 27. } else { 26. },
        );
        let (r, response) = ui.allocate_exact_size(size, Sense::click());
        widgets::input_frame(ui, t, r, open);
        let caption = truncated(
            ui,
            self.label(),
            self.font(13.),
            t.c.text_primary,
            (size.x - 39.).max(1.),
        );
        ui.painter().galley(
            pos2(r.left() + 13., r.center().y - caption.size().y / 2.),
            caption,
            t.c.text_primary,
        );
        let c = pos2(r.right() - 15., r.center().y);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![c + vec2(-3., -1.5), c + vec2(3., -1.5), c + vec2(0., 1.5)],
            t.c.text_dim,
            Stroke::NONE,
        ));
        if response.has_focus() {
            paint_focus_ring(ui.painter(), r, t.radii.md, t);
        }
        response.on_hover_cursor(CursorIcon::PointingHand)
    }

    /// The text and selected state of a choosable row.
    fn name_of(&self, row: Entry) -> Option<(&str, bool)> {
        match row {
            Entry::Group(_) => None,
            Entry::Default => Some((self.default.as_str(), self.value.is_empty() && !self.custom)),
            Entry::Installed(i) => {
                let name = self.families[i].name.as_str();
                Some((name, !self.custom && self.value == name))
            }
            Entry::Custom => Some((s_t("font_select_custom"), false)),
        }
    }

    fn draw_item(
        &self,
        ui: &Ui,
        t: &ThemeTokens,
        row: Entry,
        r: Rect,
        hover: bool,
        previews: &mut Previews,
    ) {
        let c = &t.c;
        let (label, selected) = match row {
            Entry::Group(mono) => {
                if r.top() > ui.min_rect().top() + 1. {
                    ui.painter()
                        .hline(r.x_range(), r.top() + 2., Stroke::new(1., c.divider));
                }
                let text = s_t(if mono {
                    "font_select_group_mono"
                } else {
                    "font_select_group_sans"
                })
                .to_uppercase();
                let g = truncated(
                    ui,
                    &text,
                    fonts::sans(11., Weight::SemiBold),
                    c.text_dim,
                    r.width() - 20.,
                );
                ui.painter().galley(
                    pos2(r.left() + 10., r.center().y - g.size().y / 2. + 2.),
                    g,
                    c.text_dim,
                );
                return;
            }
            Entry::Default => (self.default.as_str(), self.value.is_empty() && !self.custom),
            Entry::Installed(i) => {
                let name = self.families[i].name.as_str();
                (name, !self.custom && self.value == name)
            }
            Entry::Custom => (s_t("font_select_custom"), false),
        };
        if hover || selected {
            let fill = match (selected, hover) {
                (true, true) => c.accent_bg_strong,
                (true, false) => c.accent_bg,
                _ => c.hover_bg,
            };
            ui.painter().rect_filled(r, radius(4.), fill);
        }
        let color = if selected {
            c.accent_primary
        } else {
            c.text_primary
        };
        let width = (r.width() - 20.).max(1.);
        if let Entry::Installed(i) = row {
            let px = (14. * ui.ctx().pixels_per_point()).round().clamp(8., 72.) as u32;
            if let Some(texture) = previews.get(i, px) {
                let raw = texture.resolution_vec2();
                let scale = (14. / px as f32)
                    .min((r.height() - 4.) / raw.y)
                    .min(width / raw.x);
                let size = raw * scale;
                let dst =
                    Rect::from_min_size(pos2(r.left() + 10., r.center().y - size.y / 2.), size);
                ui.painter().image(
                    texture.id(),
                    dst,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    color,
                );
                return;
            }
        }
        let fallback = if self.mono {
            fonts::family::BUNDLED_MONO
        } else {
            fonts::family::BUNDLED_SANS
        };
        let font = FontId::new(14., egui::FontFamily::Name(fallback.into()));
        let g = truncated(ui, label, font, color, width);
        ui.painter().galley(
            pos2(r.left() + 10., r.center().y - g.size().y / 2.),
            g,
            color,
        );
    }
}

impl Picker {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        t: &ThemeTokens,
        choice: Selection<'_>,
        width: f32,
    ) -> Option<Pick> {
        let id = choice.id;
        let open = Popup::is_id_open(ui.ctx(), id);
        let response = choice.trigger(ui, t, width, open);
        if !open && !response.clicked() {
            return None;
        }
        let fresh = !open;
        if fresh {
            self.search.clear();
            self.focus_search = true;
            self.active = None;
        }
        let (size, align) = size_and_align(ui.ctx(), response.rect);
        let mut picked = None;
        Popup::from_toggle_button_response(&response)
            .id(id)
            .anchor(menu_anchor(
                response.rect,
                size.x,
                choice.column_left,
                ui.ctx().content_rect().right(),
            ))
            .align(align)
            .align_alternatives(&[])
            .gap(4.)
            .width(size.x)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                Frame::NONE
                    .fill(t.c.sidebar_bg)
                    .stroke(Stroke::new(1., t.c.divider))
                    .corner_radius(radius(6.))
                    .inner_margin(Margin::same(4))
                    .shadow(t.shadow_md.to_egui()),
            )
            .show(|ui| {
                let w = (size.x - 10.).max(1.);
                ui.set_width(w);
                ui.set_max_height(size.y - 10.);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let search_id = id.with("search");
                let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp));
                let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown));
                let accept = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                let (field, _) = ui.allocate_exact_size(vec2(w, 29.), Sense::hover());
                let search = ui.place(
                    field.shrink2(vec2(10., 5.)),
                    TextEdit::singleline(&mut self.search)
                        .id(search_id)
                        .font(fonts::sans(13., Weight::Regular))
                        .text_color(t.c.text_primary)
                        .hint_text(
                            egui::RichText::new(s_t("font_select_search_placeholder"))
                                .color(t.c.text_dim)
                                .font(fonts::sans(13., Weight::Regular)),
                        )
                        .frame(Frame::NONE)
                        .margin(Margin::ZERO),
                );
                // A newly created popup gets a hidden sizing pass. Focus
                // only once it can actually receive keyboard input.
                if !ui.is_sizing_pass() && std::mem::take(&mut self.focus_search) {
                    search.request_focus();
                }
                ui.painter().hline(
                    field.x_range(),
                    field.bottom() - 0.5,
                    Stroke::new(1., t.c.divider),
                );
                let rows = entries(choice.families, choice.mono, &self.search);
                if search.changed() {
                    self.active = None;
                }
                if up || down {
                    self.active = step(&rows, self.active, down);
                }
                if rows.is_empty() {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 42.), Sense::hover());
                    ui.painter().text(
                        r.center(),
                        egui::Align2::CENTER_CENTER,
                        s_t("font_select_no_matches"),
                        fonts::sans(13., Weight::Regular),
                        t.c.text_dim,
                    );
                }
                let mut select = if accept && !fresh {
                    self.active.or_else(|| {
                        if self.search.trim().is_empty() {
                            None
                        } else {
                            step(&rows, None, true)
                        }
                    })
                } else {
                    None
                };
                let mut list = egui::ScrollArea::vertical()
                    .id_salt(id.with("choices"))
                    .auto_shrink([false, true])
                    .min_scrolled_height(0.)
                    .max_height((size.y - 10. - field.height()).max(1.));
                if fresh || search.changed() {
                    list = list.vertical_scroll_offset(0.);
                }
                list.show(ui, |ui| {
                    crate::views::settings::a11y::group(ui, s_t("font_select_listbox_aria"));
                    for (i, entry) in rows.iter().copied().enumerate() {
                        let sense = if entry.selectable() {
                            Sense::click()
                        } else {
                            Sense::hover()
                        };
                        let height = match entry {
                            Entry::Group(_) if i > 0 => 34.,
                            Entry::Installed(_) => 31.5,
                            _ => 29.,
                        };
                        let (r, resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
                        let keyboard = self.active == Some(i);
                        if keyboard && (up || down) {
                            resp.scroll_to_me(Some(Align::Center));
                        }
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        choice.draw_item(
                            ui,
                            t,
                            entry,
                            r,
                            keyboard || resp.hovered(),
                            &mut self.previews,
                        );
                        if let Some((name, selected)) = choice.name_of(entry) {
                            crate::views::settings::a11y::selectable(&resp, name, selected);
                        }
                        if entry.selectable()
                            && resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
                        {
                            select = Some(i);
                        }
                    }
                });
                self.previews.finish_frame(ui.ctx(), choice.families);
                if let Some(i) = select
                    && let Some(entry) = rows.get(i)
                {
                    picked = match entry {
                        Entry::Default => Some(Pick::Set(String::new())),
                        Entry::Installed(i) => Some(Pick::Set(choice.families[*i].name.clone())),
                        Entry::Custom => Some(Pick::Custom),
                        Entry::Group(_) => None,
                    };
                    if picked.is_some() {
                        ui.close();
                    }
                }
            });
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::system_fonts::catalog::fixture;

    #[test]
    fn font_search_preserves_group_order_and_excludes_default_and_custom() {
        let f = fixture(&["Menlo", "Georgia", "Hack"]);
        let rows = entries(&f, true, "");
        assert_eq!(
            rows,
            [
                Entry::Default,
                Entry::Group(true),
                Entry::Installed(1),
                Entry::Installed(2),
                Entry::Group(false),
                Entry::Installed(0),
                Entry::Custom
            ]
        );
        assert_eq!(
            entries(&f, false, " E "),
            [
                Entry::Group(false),
                Entry::Installed(0),
                Entry::Group(true),
                Entry::Installed(2)
            ]
        );
        assert!(entries(&f, true, "not installed").is_empty());
        assert_eq!(step(&rows, Some(0), true), Some(2));
        assert_eq!(step(&rows, Some(5), false), Some(3));
        assert_eq!(step(&rows, Some(0), false), Some(6));
        assert_eq!(step(&[], None, true), None);
    }

    #[test]
    fn font_search_focus_accepts_typing_on_the_first_open() {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut picker = Picker::default();
        let id = Id::unique("font-focus");
        let mut after_open = String::new();
        for pass in 0..7 {
            let pointer = pos2(38., 20.);
            let events = match pass {
                1 | 2 => vec![
                    egui::Event::PointerMoved(pointer),
                    egui::Event::PointerButton {
                        pos: pointer,
                        button: egui::PointerButton::Primary,
                        pressed: pass == 1,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                5 => vec![egui::Event::Text("Menlo".into())],
                _ => vec![],
            };
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600., 410.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    picker.show(
                        ui,
                        &t,
                        Selection {
                            column_left: 0.,
                            id,
                            value: "",
                            mono: true,
                            default: "Default".into(),
                            custom: false,
                            families: &[],
                        },
                        220.,
                    );
                    after_open = picker.search.clone();
                },
            );
            out.textures_delta.clear();
        }
        assert!(Popup::is_id_open(&ctx, id));
        assert_eq!(after_open, "Menlo");
    }

    #[test]
    fn font_menu_aligns_to_wrapped_field_without_covering_sidebar() {
        let narrow = Rect::from_min_size(pos2(166., 75.), vec2(200., 26.));
        let anchor = menu_anchor(narrow, 290., 166., 468.);
        assert_eq!(anchor.right() - 290., narrow.left());
        assert_eq!(menu_anchor(narrow, 290., 166., 430.).right(), 422.);
        let wide = narrow.translate(vec2(600., 0.));
        assert_eq!(menu_anchor(wide, 290., 166., 1040.), wide);
    }

    #[test]
    fn font_menu_flips_and_stays_within_short_windows() {
        let ctx = Context::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(468., 312.))),
                ..Default::default()
            },
            |ui| {
                for (y, up) in [(50., false), (232., true)] {
                    let trigger = Rect::from_min_size(pos2(245., y), vec2(200., 26.));
                    let (size, align) = size_and_align(ui.ctx(), trigger);
                    assert_eq!(align == RectAlign::TOP_END, up);
                    assert!(size.x >= trigger.width());
                    assert!(size.y > 120.);
                    if up {
                        assert!(trigger.top() - 4. - size.y >= 8.);
                    } else {
                        assert!(trigger.bottom() + 4. + size.y <= 304.);
                    }
                }
            },
        );
        out.textures_delta.clear();
    }
}
