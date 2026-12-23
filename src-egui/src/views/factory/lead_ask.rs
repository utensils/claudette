//! The lead panel's message box.

use egui::{Id, Key, Ui};

use crate::backend::factory::Snapshot;
use crate::i18n::t as tr;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::views::text_input;

use super::para;

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let factory = &snap.factory.id;
    let key = Id::unique(("ask-lead", factory));
    let mut draft: String = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    let width = ui.available_width();
    let field = text_input(
        ui,
        t,
        &mut draft,
        tr("factoryOverview", "lead.ask_placeholder"),
        key.with("field"),
        width,
    );
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let error = key.with("error");
    if entered && !draft.trim().is_empty() {
        let target = snap
            .overview
            .lead
            .chat_session_id
            .as_ref()
            .or(snap.status.lead_session_id.as_ref())
            .map(|session| (session, &snap.status.lead_workspace_id));
        let sent = target.is_some_and(|(session, ws)| s.send_to_session(ws, session, draft.trim()));
        if sent {
            draft.clear();
        }
        ui.data_mut(|d| d.insert_temp(error, target.is_none()));
    }
    if ui.data(|d| d.get_temp(error)).unwrap_or(false) {
        para(
            ui,
            tr("factoryOverview", "lead.no_session"),
            Type::Caption,
            t.c.accent_error,
        );
    }
    ui.data_mut(|d| d.insert_temp(key, draft));
}
