//! Clipboard actions shared by the terminal shortcuts and context menu.
use super::TerminalPane;
use crate::keymap::Keymap;
use crate::os::clipboard::{OsClipboard, TextClipboard};
use crate::theme::ThemeTokens;
use crate::views::settings::sections::workspace::hotkeys::binding_parts;
use egui::{Button, Key, Response, Ui};

pub(super) fn copy(ui: &Ui, pane: &mut TerminalPane) -> bool {
    if let Some(text) = pane.engine.selection_text() {
        ui.ctx().copy_text(text);
        pane.engine.clear_selection();
        return true;
    }
    false
}

pub(super) fn paste(pane: &mut TerminalPane) {
    if !pane.read_only()
        && let Some(text) = OsClipboard::default().get_text().filter(|t| !t.is_empty())
    {
        let bytes = pane.engine.encode_paste(&text.replace("\r\n", "\n"));
        pane.write(&bytes);
        pane.engine.scroll_to_bottom();
        pane.engine.clear_selection();
    }
}

fn item(ui: &mut Ui, keymap: &Keymap, label: &'static str, action: &str) -> bool {
    let mut button = Button::new(crate::i18n::t("common", label));
    if let Some(binding) = keymap.effective_of(action) {
        let mac = cfg!(target_os = "macos");
        let shortcut = binding_parts(Some(binding), mac).join(if mac { "" } else { "+" });
        button = button.shortcut_text(shortcut);
    }
    ui.add(button).clicked()
}

/// The popup grabs keyboard focus. Return it to this pane on an action
/// or Escape. Clicking outside the popup must be free to focus another pane.
pub(super) fn menu(
    ui: &Ui,
    t: &ThemeTokens,
    resp: &Response,
    pane: &mut TerminalPane,
    keymap: &Keymap,
) -> bool {
    // The menu opens inside mouse-aware programs too; the program still
    // gets the button.
    let was_open = resp.context_menu_opened();
    let escape = was_open && ui.input(|i| i.key_pressed(Key::Escape));
    let mut acted = false;
    crate::ui::menu::context(resp, t, |ui| {
        if let Some(text) = pane.engine.selection_text()
            && item(ui, keymap, "copy", "terminal.copy-selection")
        {
            ui.ctx().copy_text(text);
            pane.engine.clear_selection();
            acted = true;
        }
        if !pane.read_only() && item(ui, keymap, "terminal_paste", "terminal.paste") {
            paste(pane);
            acted = true;
        }
        if ui
            .button(crate::i18n::t("common", "terminal_clear"))
            .clicked()
        {
            pane.engine.clear_scrollback();
            acted = true;
        }
        if acted {
            ui.close();
        }
    });
    if acted || escape {
        resp.request_focus();
        ui.ctx().request_repaint();
    }
    was_open || acted || resp.context_menu_opened()
}
