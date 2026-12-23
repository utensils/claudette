//! Templates and sharing: reset, copy as
//! `.claudette.json`, and save, apply or delete an app template.

use claudette::factory::recipe::{default_recipe, validate_recipe};
use claudette::model::Recipe;
use egui::{Id, Ui, vec2};

use crate::backend::factory::FactoryCmd;
use crate::factory_state::{FactoryAction, RecipeDraft};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::primitives::{Button, ButtonVariant, label, text, text_font};
use crate::views::factory::drawer::view_btn;
use crate::views::text_input;

use super::{act, chip, meta, model, para};

const NS: &str = "factoryRecipe";

/// The recipe as the text a repository commits.
fn claudette_json(recipe: &Recipe) -> String {
    // Structs, not `json!`, keep the fields in a fixed order.
    #[derive(serde::Serialize)]
    struct File<'a> {
        factory: Factory<'a>,
    }
    #[derive(serde::Serialize)]
    struct Factory<'a> {
        recipe: &'a Recipe,
    }
    let file = File {
        factory: Factory { recipe },
    };
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

/// An outlined 11px pill.
fn badge(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let font = sans(Type::Micro.size(), Weight::Regular);
    let g = ui.painter().layout_no_wrap(s.into(), font, t.c.text_muted);
    let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 19.0), egui::Sense::hover());
    ui.painter().rect_stroke(
        r,
        egui::CornerRadius::same(9),
        egui::Stroke::new(1.0, t.c.divider),
        egui::StrokeKind::Inside,
    );
    let at = r.center() - g.size() / 2.0;
    ui.painter().galley(at, g, t.c.text_muted);
}

/// The bordered "Templates and sharing" box.
pub(super) fn templates_bar(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, d: &mut RecipeDraft) {
    let width = ui.available_width();
    egui::Frame::NONE
        .stroke(egui::Stroke::new(1.0, t.c.divider))
        .corner_radius(crate::ui::primitives::radius(t.radii.lg))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(width - 34.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            contents(ui, s, t, d);
        });
}

fn contents(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, d: &mut RecipeDraft) {
    let title = sans(14.0, Weight::SemiBold);
    label(
        ui,
        text_font(tr(NS, "templates.title"), title, t.c.text_primary),
    );
    ui.add_space(12.0);
    let can_save = validate_recipe(&d.recipe).iter().all(|i| i.is_warning());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12., 8.);
        if view_btn(ui, t, tr(NS, "templates.reset"), false, true) {
            d.recipe = default_recipe();
            d.notice = Some(tr(NS, "templates.reset_done").into());
        }
        if view_btn(ui, t, tr(NS, "templates.copy"), false, true) {
            s.act(Action::Copy(claudette_json(&d.recipe)));
            d.notice = Some(tr(NS, "templates.copied").into());
        }
    });
    ui.add_space(12.0);
    super::super::hint(ui, t, tr(NS, "templates.copy_hint"));
    ui.add_space(12.0);
    label(
        ui,
        text(tr(NS, "templates.name"), Type::Caption, t.c.text_muted),
    );
    ui.add_space(6.0);
    // The Save button drops under the field when both don't fit.
    let room = ui.available_width();
    let stacked = room < 330.0;
    let layout = if stacked {
        egui::Layout::top_down(egui::Align::Min)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    // Sized to one row, or the field takes the modal's whole height.
    ui.allocate_ui_with_layout(vec2(room, 36.0), layout, |ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 8.0);
        let field = if stacked { room } else { room - 142.0 };
        text_input(
            ui,
            t,
            &mut d.template_name,
            "",
            Id::unique("recipe-template-name"),
            field,
        );
        let ready = can_save && !d.template_name.trim().is_empty();
        if view_btn(ui, t, tr(NS, "templates.save"), false, ready) {
            act(
                s,
                FactoryAction::Run(FactoryCmd::SaveTemplate {
                    name: d.template_name.trim().to_string(),
                    recipe: Box::new(d.recipe.clone()),
                }),
            );
        }
    });
    if !can_save {
        ui.add_space(8.0);
        para(
            ui,
            tr(NS, "templates.save_blocked"),
            Type::Caption,
            t.c.text_muted,
        );
    }
    ui.add_space(12.0);
    for tpl in claudette::factory::templates::builtin_templates() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(12., 8.);
            label(ui, text(&tpl.name, Type::Body, t.c.text_primary));
            badge(ui, t, tr(NS, "templates.builtin_badge"));
            // At the right of the line, or of the next one.
            let font = sans(Type::Caption.size(), Weight::Regular);
            let g = ui.painter().layout_no_wrap(
                tr(NS, "templates.apply").into(),
                font,
                t.c.text_primary,
            );
            // `view_btn`'s width, and a point so rounding cannot wrap it.
            let apply = g.size().x + 35.0;
            if ui.available_rect_before_wrap().width() < apply {
                ui.end_row();
            }
            let rest = ui.available_rect_before_wrap().width();
            ui.add_space((rest - apply).max(0.0));
            if view_btn(ui, t, tr(NS, "templates.apply"), false, true) {
                d.notice = Some(tf(NS, "templates.applied", &[("name", &tpl.name)]));
                d.recipe = tpl.recipe;
            }
        });
        ui.add_space(12.0);
    }
    super::super::hint(ui, t, tr(NS, "templates.builtin_hint"));
    ui.add_space(12.0);
    // A bar that comes back after a failed load reads again.
    let seen = Id::unique("recipe-templates-seen");
    let frame = ui.ctx().cumulative_frame_nr();
    let remounted = ui
        .data(|d| d.get_temp::<u64>(seen))
        .is_none_or(|last| last + 1 < frame);
    ui.data_mut(|d| d.insert_temp(seen, frame));
    let factories = &mut s.settings_ui.workspace.factories;
    if remounted && factories.load_error.is_some() {
        factories.requested = false;
    }
    crate::views::settings::sections::workspace::factories::ensure_templates(s);
    let load_error = s.settings_ui.workspace.factories.load_error.clone();
    let user = s
        .settings_ui
        .workspace
        .factories
        .templates
        .clone()
        .unwrap_or_default();
    if let Some(message) = load_error {
        let shown = tf(NS, "templates.load_error", &[("message", &message)]);
        para(ui, &shown, Type::Caption, t.c.accent_error);
        ui.add_space(8.0);
    }
    if user.is_empty() {
        para(ui, tr(NS, "templates.none"), Type::Caption, t.c.text_dim);
    }
    // The template whose Delete was pressed once.
    let confirm = Id::unique("recipe-template-delete");
    let mut confirming = ui.data(|d| d.get_temp::<String>(confirm));
    for (i, tpl) in user.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 6.);
            label(ui, text(&tpl.name, Type::Body, t.c.text_primary));
            if i == 0 {
                chip(ui, t, tr(NS, "templates.default_badge"));
            }
            meta(
                ui,
                model::plural(tpl.recipe.roles.len(), "role", "roles"),
                t.c.text_dim,
            );
            if Button::ghost(tr(NS, "templates.apply"))
                .small()
                .show(ui, t)
                .clicked()
            {
                d.recipe = tpl.recipe.clone();
                d.notice = Some(tf(NS, "templates.applied", &[("name", &tpl.name)]));
            }
            if confirming.as_deref() == Some(tpl.name.as_str()) {
                if Button::new(tr(NS, "templates.delete_confirm"))
                    .variant(ButtonVariant::Destructive)
                    .small()
                    .show(ui, t)
                    .clicked()
                {
                    let name = tpl.name.clone();
                    d.notice = Some(tf(NS, "templates.deleted", &[("name", &name)]));
                    act(s, FactoryAction::Run(FactoryCmd::DeleteTemplate { name }));
                    confirming = None;
                }
                if Button::ghost(tr(NS, "templates.keep"))
                    .small()
                    .show(ui, t)
                    .clicked()
                {
                    confirming = None;
                }
            } else if Button::ghost(tr(NS, "templates.delete"))
                .small()
                .show(ui, t)
                .clicked()
            {
                confirming = Some(tpl.name.clone());
            }
        });
    }
    ui.data_mut(|d| {
        d.remove::<String>(confirm);
        if let Some(name) = confirming {
            d.insert_temp(confirm, name);
        }
    });
    if !user.is_empty() {
        para(
            ui,
            tr(NS, "templates.default_hint"),
            Type::Caption,
            t.c.text_dim,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The copy half of the copy/load contract:
    /// copying the fixture's recipe gives back the fixture's text.
    #[test]
    fn copying_a_recipe_writes_the_frozen_claudette_json() {
        const FROZEN: &str =
            include_str!("../../../../../src/tests/fixtures/factory/claudetteJson.fixture.json");
        let file: serde_json::Value = serde_json::from_str(FROZEN).unwrap();
        let recipe: Recipe = serde_json::from_value(file["factory"]["recipe"].clone()).unwrap();
        let copied = claudette_json(&recipe);
        let value: serde_json::Value = serde_json::from_str(&copied).unwrap();
        assert_eq!(value, file);
        // The roles are written field for field in the fixture's order
        // (the fixture only puts `guidance` ahead of them).
        let roles = |text: &str| {
            let from = text.find("\"roles\": [").unwrap();
            let to = text.rfind(']').unwrap();
            text[from..=to].to_owned()
        };
        assert_eq!(roles(&copied), roles(FROZEN));
    }

    #[test]
    fn copied_text_is_the_claudette_json_factory_block() {
        let recipe = default_recipe();
        let v: serde_json::Value = serde_json::from_str(&claudette_json(&recipe)).unwrap();
        let back: Recipe = serde_json::from_value(v["factory"]["recipe"].clone()).unwrap();
        assert_eq!(back, recipe);
    }
}
