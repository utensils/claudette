//! The account belongs to the workspace, even when two chats use different models.
use super::*;
use crate::{
    backend::settings::agents::accounts::Selection, i18n::t as tr, ui::primitives::truncated,
    views::settings::sections::agents::accounts,
};
use claudette::model::WorkspaceClaudeAccountChoice as Choice;

fn label<'a>(menu: &'a Selection, id: Option<&'a str>) -> &'a str {
    let Some(id) = id else {
        return tr("chat", "claude_account_system_login");
    };
    menu.enabled
        .iter()
        .find(|a| a.id == id)
        .map_or(id, |a| a.label.as_str())
}

pub(super) fn current(s: &mut AppState, ws: &str, provider: Option<&str>) -> Option<String> {
    if !matches!(provider, None | Some("anthropic")) {
        return None;
    }
    accounts::request(s, ws, None);
    let menu = s.settings_ui.agents.accounts.get(ws)?;
    (!menu.enabled.is_empty()).then(|| label(menu, menu.effective_id.as_deref()).into())
}

pub(super) fn reservation(ui: &Ui, label: Option<&str>, space: f32) -> Option<f32> {
    let Some(label) = label else { return Some(0.) };
    if space < 96. {
        return None;
    }
    let text = ui.painter().layout_no_wrap(
        label.to_owned(),
        sans(Type::Caption.size(), Weight::Medium),
        Color32::WHITE,
    );
    Some((text.size().x + 66.).min(space).min(196.))
}

fn disabled(s: &AppState, ws: &str, cs: &str) -> bool {
    s.session_running(cs)
        || s.agents.prompts.contains_key(cs)
        || s.settings_ui.agents.accounts.switching(ws)
}

pub(super) fn pill(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    ws: &str,
    cs: &str,
    label: &str,
    rect: Rect,
) -> f32 {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("account", ws))
            .max_rect(rect),
    );
    if disabled(s, ws, cs) {
        child.disable();
    }
    let (resp, width) = chip(
        &mut child,
        t,
        rect.left(),
        rect.center().y,
        Some("key"),
        label,
        false,
        true,
        rect.width() - 6.,
    );
    let resp = resp.control_hint(tr("chat", "claude_account_pill_title"));
    if !resp.enabled() {
        return width + 6.;
    }
    egui::Popup::menu(&resp)
        .align(egui::RectAlign::TOP_START)
        .gap(8.)
        .frame(
            crate::ui::primitives::surface_frame(t, crate::ui::primitives::Level::Overlay, 4.)
                .corner_radius(radius(8.)),
        )
        .show(|ui| {
            let screen = ui.ctx().content_rect();
            ui.set_width((screen.width() - 42.).clamp(100., 230.));
            let h = overflow::menu_height(
                resp.rect.top() - screen.top(),
                ui.ctx().zoom_factor(),
                cfg!(target_os = "macos"),
            );
            egui::ScrollArea::vertical().max_height(h).show(ui, |ui| {
                rows(ui, s, t, ws, Some(&resp));
            });
        });
    width + 6.
}

pub(super) fn compact(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    ws: &str,
    cs: &str,
    label: &str,
) {
    ui.add_enabled_ui(!disabled(s, ws, cs), |ui| {
        egui::CollapsingHeader::new(format!(
            "{} · {label}",
            tr("chat", "claude_account_menu_title")
        ))
        .id_salt(("account", ws))
        .show(ui, |ui| rows(ui, s, t, ws, None));
    });
    ui.separator();
}

// The menu starts on Repository default and wraps at both ends.
fn navigation(ui: &Ui, button: &Response, count: usize) -> (Option<usize>, Option<usize>) {
    let id = button.id.with("row");
    let opened = button.clicked();
    let current = if opened {
        0
    } else {
        ui.data(|d| d.get_temp::<usize>(id))
            .unwrap_or_default()
            .min(count - 1)
    };
    let (next, accept) = ui.input_mut(|i| {
        let mut pressed = |key| i.consume_key(Modifiers::NONE, key);
        let next = if pressed(Key::ArrowDown) {
            Some((current + 1) % count)
        } else if pressed(Key::ArrowUp) {
            Some((current + count - 1) % count)
        } else if pressed(Key::Home) {
            Some(0)
        } else if pressed(Key::End) {
            Some(count - 1)
        } else {
            None
        };
        let accept = !opened && (pressed(Key::Enter) || pressed(Key::Space));
        (next, accept)
    });
    let active = next.unwrap_or(current);
    ui.data_mut(|d| d.insert_temp(id, active));
    if next.is_some() {
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    }
    (next, accept.then_some(active))
}

fn rows(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, button: Option<&Response>) {
    let Some(menu) = s.settings_ui.agents.accounts.get(ws) else {
        return;
    };
    ui.spacing_mut().item_spacing.y = 0.;
    caption(ui, t, tr("chat", "claude_account_menu_title"), 4.);
    let (focus, accept) = button
        .map(|b| navigation(ui, b, menu.enabled.len() + 2))
        .unwrap_or_default();
    let mut choice = None;
    if row(
        ui,
        t,
        tr("chat", "claude_account_repo_default"),
        Some(label(menu, menu.default_id.as_deref())),
        menu.choice == Choice::Inherit,
        focus == Some(0),
    ) || accept == Some(0)
    {
        choice = Some(Choice::Inherit);
    }
    if row(
        ui,
        t,
        label(menu, None),
        None,
        menu.choice == Choice::SystemLogin,
        focus == Some(1),
    ) || accept == Some(1)
    {
        choice = Some(Choice::SystemLogin);
    }
    for (idx, a) in menu.enabled.iter().enumerate() {
        if row(
            ui,
            t,
            &a.label,
            None,
            matches!(&menu.choice, Choice::Account(id) if id == &a.id),
            focus == Some(idx + 2),
        ) || accept == Some(idx + 2)
        {
            choice = Some(Choice::Account(a.id.clone()));
        }
    }
    caption(ui, t, tr("chat", "claude_account_switch_hint"), 8.);
    if let Some(next) = choice {
        if next != menu.choice {
            accounts::request(s, ws, Some(next));
        }
        if let Some(button) = button {
            button.request_focus();
        }
        ui.close_kind(egui::UiKind::Menu);
    }
}

fn caption(ui: &mut Ui, t: &ThemeTokens, text: &str, bottom: f32) {
    let width = ui.available_width();
    let g = crate::views::settings::widgets::galley_wrapped(
        ui,
        text,
        sans(12., Weight::Regular),
        t.c.text_muted,
        (width - 16.).max(1.),
        16.,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(width, g.size().y + 4. + bottom), Sense::hover());
    ui.painter()
        .galley(rect.min + vec2(8., 4.), g, t.c.text_muted);
}

fn row(
    ui: &mut Ui,
    t: &ThemeTokens,
    title: &str,
    desc: Option<&str>,
    selected: bool,
    focus: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), if desc.is_some() { 44. } else { 30. }),
        Sense::click(),
    );
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if focus {
        resp.request_focus();
    }
    if focus || resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    let p = ui.painter();
    if focus || resp.hovered() || resp.has_focus() {
        p.rect_filled(rect, radius(t.radii.md), t.c.hover_bg);
    }
    if selected {
        icons::paint(
            p,
            Rect::from_center_size(pos2(rect.left() + 16., rect.center().y), Vec2::splat(14.)),
            "check",
            t.c.text_muted,
        );
    }
    let width = rect.width() - 40.;
    let g = truncated(
        ui,
        title,
        sans(13., Weight::Regular),
        t.c.text_primary,
        width,
    );
    let y = rect.center().y - g.size().y * 0.5 - if desc.is_some() { 8. } else { 0. };
    p.galley(pos2(rect.left() + 32., y), g, t.c.text_primary);
    if let Some(value) = desc {
        let g = truncated(ui, value, sans(12., Weight::Regular), t.c.text_muted, width);
        p.galley(pos2(rect.left() + 32., y + 17.), g, t.c.text_muted);
    }
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_keys_wrap_and_select_without_reentering_egui_input() {
        let ctx = egui::Context::default();
        for (key, expected) in [
            (Key::ArrowUp, (Some(2), None)),
            (Key::ArrowDown, (Some(0), None)),
            (Key::End, (Some(2), None)),
            (Key::Enter, (None, Some(2))),
            (Key::Home, (Some(0), None)),
            (Key::Space, (None, Some(0))),
        ] {
            let input = egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let (_, response) = ui.allocate_exact_size(vec2(110., 28.), Sense::click());
                assert_eq!(navigation(ui, &response, 3), expected);
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn no_workspace_account_request_on_other_providers() {
        let mut s = AppState::default();
        assert!(current(&mut s, "w", Some("codex")).is_none());
        assert!(current(&mut s, "w", Some("ollama")).is_none());
        assert!(s.outbox.is_empty());
        assert!(current(&mut s, "w", None).is_none());
        assert!(current(&mut s, "w", Some("anthropic")).is_none());
        assert_eq!(s.outbox.len(), 1);
    }
}
