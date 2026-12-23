//! Accessible names for controls that are painted or carry no text of
//! their own.

use egui::accesskit::Role;
use egui::{Context, Id, Response, Ui, WidgetInfo};

/// Name a painted button or row.
pub(crate) fn button(resp: &Response, name: &str) {
    let enabled = resp.enabled();
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, name));
}

/// Name a painted row that can be the selected one.
pub(crate) fn selectable(resp: &Response, name: &str, selected: bool) {
    let enabled = resp.enabled();
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, enabled, selected, name));
}

/// Name a widget that already has a node, keeping its role and value.
pub(crate) fn label(ctx: &Context, id: Id, name: &str) {
    ctx.accesskit_node_builder(id, |node| node.set_label(name));
}

/// Name the first widget `add` allocates, for helpers that keep its response.
pub(crate) fn next<R>(ui: &mut Ui, role: Role, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.next_auto_id();
    let out = add(ui);
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(role);
        node.set_label(name);
    });
    out
}

/// Name a switch drawn by `add`; `on` is its state before any click.
pub(crate) fn switch<R>(ui: &mut Ui, name: &str, on: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.next_auto_id();
    let out = add(ui);
    if let Some(resp) = ui.ctx().read_response(id) {
        let enabled = resp.enabled();
        resp.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, enabled, on, name));
    }
    out
}

/// Name the region `ui` lays out.
pub(crate) fn group(ui: &Ui, name: &str) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(Role::Group);
        node.set_label(name);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painted_and_unlabeled_controls_are_named() {
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        ctx.enable_accesskit();
        let mut text = String::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            group(ui, "Region");
            switch(ui, "A switch", true, |ui| {
                crate::views::settings::widgets::switch(ui, &t, true)
            });
            let (_, resp) = ui.allocate_exact_size(egui::vec2(20., 20.), egui::Sense::click());
            button(&resp, "A button");
            next(ui, Role::Slider, "A slider", |ui| {
                ui.allocate_exact_size(egui::vec2(20., 20.), egui::Sense::click())
            });
            let resp = ui.text_edit_singleline(&mut text);
            label(ui.ctx(), resp.id, "A field");
        });
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        for want in ["Region", "A switch", "A button", "A slider", "A field"] {
            assert!(nodes.iter().any(|(_, n)| n.label() == Some(want)), "{want}");
        }
    }
}
