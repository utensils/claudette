//! Inline tab rename: chat sessions (F2, double click or the menu) and
//! files (the menu).
use super::{CLOSE, Entry, GAP, ICON, Kind, PAD_X};
use crate::explorer::Intent;
use crate::state::{Action, AppState};
use crate::views::Cx;
use crate::workspace_tabs::Tab;
use egui::{Id, Key, Rect, Stroke, Ui, vec2};

#[derive(Default, Clone)]
pub(super) struct Editing {
    target: Option<Tab>,
    name: String,
    focus: bool,
    error: Option<&'static str>,
}

impl Editing {
    pub fn load(ui: &Ui, ws: &str) -> Self {
        ui.data(|d| d.get_temp(Id::unique(("rename-tab", ws))))
            .unwrap_or_default()
    }

    pub fn store(self, ui: &Ui, ws: &str) {
        ui.data_mut(|d| d.insert_temp(Id::unique(("rename-tab", ws)), self));
    }

    pub fn matches(&self, e: &Entry) -> bool {
        self.target.as_ref() == Some(&e.key())
    }

    pub fn start(&mut self, e: &Entry) {
        if matches!(e.kind, Kind::Chat { .. } | Kind::File { .. }) {
            *self = Self {
                target: Some(e.key()),
                name: e.name.clone(),
                focus: true,
                error: None,
            };
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        s: &mut AppState,
        cx: &Cx,
        ws: &str,
        rect: Rect,
        e: &Entry,
    ) {
        let id = Id::unique(("tab-name", e.key()));
        let rect = Rect::from_min_max(
            rect.min + vec2(PAD_X + ICON + GAP - 4.0, 5.0),
            rect.max - vec2(CLOSE, 5.0),
        );
        let border = if self.error.is_some() {
            cx.t.c.status_stopped
        } else {
            cx.t.c.focus_ring
        };
        ui.painter().rect(
            rect,
            4.0,
            cx.t.c.chat_input_bg,
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink(3.0))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let mut output = egui::TextEdit::singleline(&mut self.name)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(child.available_width())
            .show(&mut child);
        let label = crate::i18n::tf("chat", "tab_rename_aria", &[("name", &e.name)]);
        output.response.widget_info(|| {
            let mut info = egui::WidgetInfo::text_edit(true, &self.name, &self.name, "");
            info.label = Some(label.clone());
            info
        });
        if output.response.changed() {
            self.error = None;
        }
        if let Some(key) = self.error {
            (*output.response)
                .clone()
                .on_hover_text(crate::i18n::t("modals", key));
        }
        if self.focus {
            output.response.request_focus();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(self.name.chars().count()),
                )));
            output.state.store(ui.ctx(), id);
            self.focus = false;
        } else if escape {
            self.target = None;
        } else if output.response.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter)) {
            self.submit(s, ws, e);
        }
    }

    /// Ends the edit, unless a file name is not usable (`validatePathName`).
    fn submit(&mut self, s: &mut AppState, ws: &str, e: &Entry) {
        let name = self.name.trim();
        match &e.kind {
            Kind::Chat { id, .. } if !name.is_empty() && name != e.name => {
                s.send(crate::backend::Command::RenameSession {
                    chat_session_id: id.clone(),
                    name: name.into(),
                });
            }
            Kind::File { path, .. } if name != e.name => {
                if let Some(key) = crate::backend::file_ops::name_error(name) {
                    self.error = Some(key);
                    return;
                }
                let dir = crate::explorer::parent(path);
                let slash = if dir.is_empty() { "" } else { "/" };
                s.act(Action::Explorer(Intent::RenameTo {
                    ws: ws.into(),
                    from: path.clone(),
                    to: format!("{dir}{slash}{name}"),
                }));
            }
            _ => {}
        }
        self.target = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_rename_keeps_the_folder_and_holds_a_bad_name() {
        let mut s = AppState::default();
        let entry = Entry {
            kind: Kind::File {
                path: "src/a.rs".into(),
                dirty: false,
                external: false,
                git: None,
            },
            name: "a.rs".into(),
            active: true,
        };
        let mut edit = Editing::default();
        edit.start(&entry);
        edit.name = "x/y".into();
        edit.submit(&mut s, "w", &entry);
        assert!(edit.matches(&entry) && edit.error.is_some());
        edit.name = "b.rs".into();
        edit.submit(&mut s, "w", &entry);
        assert!(!edit.matches(&entry));
        assert!(s.actions.iter().any(|a| matches!(
            a,
            Action::Explorer(Intent::RenameTo { to, .. }) if to == "src/b.rs"
        )));
    }
}
