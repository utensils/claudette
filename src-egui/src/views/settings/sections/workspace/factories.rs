//! Workspaces › Factories: the silence threshold, then the app's
//! recipe templates (list, edit, delete with an inline confirm, new). The
//! template editor reuses the factory Recipe tab's editor.

use claudette::factory::recipe::{RecipeTemplate, validate_recipe};
use claudette::factory::review_rounds::review_loop_lines;
use claudette::model::Recipe;
use egui::{Id, Stroke, Ui};

use super::{Cmd, kit, send};
use crate::backend::settings::workspace::Update;
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::{Button, radius};
use crate::views::Cx;
use crate::views::settings::widgets::{self, INPUT_H, Row, row};

pub const SILENCE_KEY: &str = "factory_silence_threshold_seconds";
pub const DEFAULT_SILENCE: i64 = 600;
pub const MAX_SILENCE: i64 = 86_400;
pub const MIN_SILENCE: i64 = 30;

#[derive(Debug, Clone)]
pub struct Editing {
    /// The name when editing started; `None` for a new template.
    pub original: Option<String>,
    pub name: String,
    pub recipe: Recipe,
}

#[derive(Debug, Default)]
pub struct FactoriesState {
    pub requested: bool,
    pub templates: Option<Vec<RecipeTemplate>>,
    pub editing: Option<Editing>,
    pub confirm_delete: Option<String>,
    pub error: Option<String>,
    /// The templates could not be read; both template lists show it.
    pub load_error: Option<String>,
    pub saving: bool,
    pub save_error: Option<String>,
    pub silence_text: String,
    pub silence_error: Option<String>,
}

/// A whole number (raised to the minimum), else
/// the default.
pub fn stored_silence(raw: Option<&str>) -> i64 {
    let text = raw.unwrap_or("").trim();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return DEFAULT_SILENCE;
    }
    match text.parse::<i64>() {
        Ok(n) => n.max(MIN_SILENCE),
        Err(_) => DEFAULT_SILENCE,
    }
}

/// Digits only.
pub fn parse_silence(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// The commit's outcome: a value to save, or the message to show.
pub fn check_silence(text: &str) -> Result<i64, String> {
    let ns = "factorySettings";
    let n = parse_silence(text).ok_or_else(|| t(ns, "silence.invalid").to_string())?;
    if n < MIN_SILENCE {
        return Err(tf(ns, "silence.too_low", &[("min", &MIN_SILENCE)]));
    }
    if n > MAX_SILENCE {
        return Err(tf(ns, "silence.too_high", &[("max", &MAX_SILENCE)]));
    }
    Ok(n)
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let f = &mut s.settings_ui.workspace.factories;
    match u {
        Update::Templates(Ok(list)) => {
            f.templates = Some(list);
            f.load_error = None;
        }
        Update::Templates(Err(e)) => {
            f.templates = Some(Vec::new());
            f.load_error = Some(e);
        }
        Update::TemplatesChanged { saved, result } => {
            if saved {
                f.saving = false;
            }
            match result {
                Ok(list) => {
                    f.templates = Some(list);
                    if saved {
                        f.editing = None;
                        f.save_error = None;
                    } else {
                        f.confirm_delete = None;
                    }
                }
                Err(e) if saved => f.save_error = Some(e),
                Err(e) => f.error = Some(e),
            }
        }
        Update::DefaultRecipe(recipe) => {
            f.editing = Some(Editing {
                original: None,
                name: String::new(),
                recipe: *recipe,
            })
        }
        _ => {}
    }
}

fn fr(k: &'static str) -> &'static str {
    t("factoryRecipe", k)
}

pub(crate) fn ensure_templates(s: &mut AppState) {
    if !s.settings_ui.workspace.factories.requested {
        s.settings_ui.workspace.factories.requested = true;
        s.settings_ui.workspace.factories.error = None;
        s.settings_ui.workspace.factories.load_error = None;
        send(s, Cmd::ListTemplates);
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    ensure_templates(s);
    widgets::section_title(ui, t_, fr("settings.title"));
    ui.add_space(13.0);
    ui.scope(|ui| {
        // Descriptions are at most 640px wide.
        ui.set_max_width(640.0_f32.min(ui.available_width()));
        kit::hint(ui, fr("settings.description"), 13.0, t_.c.text_dim);
    });
    ui.add_space(44.0);
    silence_row(ui, s, cx);
    ui.add_space(20.0);

    let f = &mut s.settings_ui.workspace.factories;
    for e in f.load_error.iter().chain(&f.error) {
        kit::hint(ui, e, 12.0, t_.c.accent_error);
        ui.add_space(16.0);
    }
    let mut edit = None;
    let mut delete = None;
    if let Some(list) = &f.templates {
        if list.is_empty() && f.editing.is_none() {
            kit::hint(ui, fr("templates.none"), 11.0, t_.c.text_muted);
            ui.add_space(16.0);
        }
        for (i, tpl) in list.iter().enumerate() {
            template_item(
                ui,
                t_,
                tpl,
                i == 0,
                &mut f.confirm_delete,
                &mut edit,
                &mut delete,
            );
            ui.add_space(8.0);
        }
        if !list.is_empty() {
            kit::hint(ui, fr("templates.default_hint"), 11.0, t_.c.text_muted);
            ui.add_space(16.0);
        }
    }
    if let Some(tpl) = edit {
        f.editing = Some(Editing {
            original: Some(tpl.name.clone()),
            name: tpl.name,
            recipe: tpl.recipe,
        });
        f.save_error = None;
    }
    if let Some(name) = delete {
        f.error = None;
        send(s, Cmd::DeleteTemplate(name));
    }
    if s.settings_ui.workspace.factories.editing.is_some() {
        template_editor(ui, s, cx);
    } else if factory_btn(ui, t_, fr("settings.new"), true, false).clicked() {
        s.settings_ui.workspace.factories.error = None;
        send(s, Cmd::DefaultRecipe);
    }
}

/// The editor's buttons, plain and primary.
fn factory_btn(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    enabled: bool,
    primary: bool,
) -> egui::Response {
    let fg =
        t.c.text_primary
            .gamma_multiply(if enabled { 1.0 } else { 0.5 });
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), sans(12.0, Weight::Regular), fg);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + 34.0, 36.6), sense);
    let bg = if enabled && resp.hovered() {
        t.c.hover_bg
    } else if primary {
        t.c.accent_bg
    } else {
        t.c.selected_bg
    };
    ui.painter().rect(
        rect,
        radius(t.radii.md),
        bg,
        Stroke::new(1.0, t.c.divider),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), rect, t.radii.md, t);
    }
    resp
}

fn template_item(
    ui: &mut Ui,
    t_: &ThemeTokens,
    tpl: &RecipeTemplate,
    first: bool,
    confirm: &mut Option<String>,
    edit: &mut Option<RecipeTemplate>,
    delete: &mut Option<String>,
) {
    let frame = egui::Frame::NONE
        .stroke(Stroke::new(1.0, t_.c.divider))
        .corner_radius(radius(t_.radii.md))
        .inner_margin(egui::Margin::same(12));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            crate::ui::primitives::label(
                ui,
                crate::ui::primitives::text(
                    &tpl.name,
                    crate::theme::fonts::Type::Caption,
                    t_.c.text_primary,
                ),
            );
            if first {
                kit::pill(
                    ui,
                    t_,
                    fr("templates.default_badge"),
                    11.0,
                    t_.c.text_muted,
                    Some(t_.c.divider),
                    None,
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if confirm.as_deref() == Some(tpl.name.as_str()) {
                    if factory_btn(ui, t_, fr("templates.keep"), true, false).clicked() {
                        *confirm = None;
                    }
                    if Button::new(fr("templates.delete_confirm"))
                        .variant(crate::ui::primitives::ButtonVariant::Destructive)
                        .small()
                        .show(ui, t_)
                        .clicked()
                    {
                        *delete = Some(tpl.name.clone());
                    }
                } else if factory_btn(ui, t_, fr("templates.delete"), true, false).clicked() {
                    *confirm = Some(tpl.name.clone());
                }
                if factory_btn(ui, t_, fr("settings.edit"), true, false).clicked() {
                    *edit = Some(tpl.clone());
                }
            });
        });
    });
}

fn template_editor(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let f = &mut s.settings_ui.workspace.factories;
    let Some(ed) = f.editing.as_mut() else {
        return;
    };
    let mut save = false;
    let mut cancel = false;
    let mut request = None;
    let frame = egui::Frame::NONE
        .stroke(Stroke::new(1.0, t_.c.divider))
        .corner_radius(radius(t_.radii.lg))
        .inner_margin(egui::Margin::same(16));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.vertical(|ui| {
            kit::hint(ui, fr("templates.name"), 11.0, t_.c.text_muted);
            ui.add_space(4.0);
            let w = ui.available_width().min(360.0);
            widgets::text_field(
                ui,
                t_,
                Id::unique("factory-template-name"),
                &mut ed.name,
                "",
                w,
            );
            if ed.name.chars().count() > 80 {
                ed.name = ed.name.chars().take(80).collect();
            }
            let name = ed.name.trim().to_string();
            if let Some(orig) = &ed.original
                && name != *orig
            {
                kit::hint(
                    ui,
                    &tf("factoryRecipe", "settings.rename_hint", &[("name", orig)]),
                    11.0,
                    t_.c.text_muted,
                );
            }
        });
        kit::hint(ui, fr("settings.no_prompt_check"), 11.0, t_.c.text_muted);
        let lines = review_loop_lines(&ed.recipe);
        crate::views::factory::recipe_view::recipe_editor(
            ui,
            t_,
            &mut ed.recipe,
            "settings-template",
            false,
            &lines,
            s.factory.prompts.catalog("settings-template"),
        );
        let (prompts_ok, cmd) = crate::views::factory::live_controls::prompt_tools(
            ui,
            t_,
            &mut s.factory.prompts,
            crate::factory_state::prompts::Scope::Template,
            &ed.recipe,
        );
        request = cmd;
        let ok = prompts_ok && validate_recipe(&ed.recipe).iter().all(|i| i.is_warning());
        let name_ok = !ed.name.trim().is_empty();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let label = if f.saving {
                t("factoryRecipe", "drawer.saving")
            } else {
                fr("settings.save")
            };
            if factory_btn(ui, t_, label, !f.saving && name_ok && ok, true).clicked() {
                save = true;
            }
            if factory_btn(ui, t_, fr("settings.cancel"), true, false).clicked() {
                cancel = true;
            }
            if let Some(e) = &f.save_error {
                kit::hint(ui, e, 12.0, t_.c.accent_error);
            }
        });
    });
    if cancel {
        f.editing = None;
        f.save_error = None;
    } else if save && let Some(ed) = &f.editing {
        f.saving = true;
        f.save_error = None;
        let cmd = Cmd::SaveTemplate {
            name: ed.name.trim().to_string(),
            recipe: Box::new(ed.recipe.clone()),
        };
        send(s, cmd);
    }
    if cancel || save {
        s.factory.prompts.forget("settings-template");
    } else if let Some(cmd) = request {
        s.send(crate::backend::Command::Factory(cmd));
    }
}

/// Save a typed threshold when the page is left with the field focused.
pub(crate) fn flush(s: &mut AppState) {
    let saved = stored_silence(s.settings.get(SILENCE_KEY).map(String::as_str));
    if let Ok(n) = check_silence(&s.settings_ui.workspace.factories.silence_text)
        && n != saved
    {
        s.set_setting(SILENCE_KEY, n.to_string());
    }
}

fn silence_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let id = Id::unique("factory-silence");
    let saved = stored_silence(s.settings.get(SILENCE_KEY).map(String::as_str));
    // The frame that moves focus away must keep the text for `lost_focus`.
    let editing = ui.memory(|m| m.has_focus(id)) || s.settings_ui.last_focus == Some(id);
    if !editing && s.settings_ui.workspace.factories.silence_error.is_none() {
        s.settings_ui.workspace.factories.silence_text = saved.to_string();
    }
    let desc = tf(
        "factorySettings",
        "silence.description",
        &[("default", &DEFAULT_SILENCE), ("min", &MIN_SILENCE)],
    );
    let f = &mut s.settings_ui.workspace.factories;
    let mut commit = false;
    row(
        ui,
        t_,
        Row::new("", t("factorySettings", "silence.label"))
            .desc(&desc)
            .control(80.0, INPUT_H),
        |ui| commit = widgets::text_field(ui, t_, id, &mut f.silence_text, "", 80.0).lost_focus(),
    );
    if let Some(e) = &f.silence_error {
        kit::hint(ui, e, 12.0, t_.c.accent_error);
        ui.add_space(8.0);
    }
    if commit {
        match check_silence(&f.silence_text) {
            Ok(n) => {
                f.silence_error = None;
                if n != saved {
                    s.set_setting(SILENCE_KEY, n.to_string());
                }
            }
            Err(e) => {
                f.silence_error = Some(e);
                f.silence_text = saved.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_silence_reads_like_the_backend() {
        assert_eq!(stored_silence(None), 600);
        assert_eq!(stored_silence(Some("abc")), 600);
        assert_eq!(stored_silence(Some("1.5")), 600);
        assert_eq!(stored_silence(Some(" 120 ")), 120);
        assert_eq!(stored_silence(Some("5")), 30);
        assert_eq!(stored_silence(Some("-5")), 30);
        assert_eq!(stored_silence(Some("+90")), 90);
    }

    #[test]
    fn silence_commit_validates_with_messages() {
        assert_eq!(check_silence(" 45 "), Ok(45));
        assert_eq!(
            check_silence("x").unwrap_err(),
            "Enter a whole number of seconds. The saved value is unchanged."
        );
        assert!(
            check_silence("29")
                .unwrap_err()
                .contains("at least 30 seconds")
        );
        assert!(
            check_silence("86401")
                .unwrap_err()
                .contains("at most 86400 seconds")
        );
        assert_eq!(parse_silence("-3"), None);
    }

    #[test]
    fn a_failed_template_load_is_reported_until_one_succeeds() {
        let mut s = AppState::default();
        apply_update(&mut s, Update::Templates(Err("locked".into())));
        let f = &s.settings_ui.workspace.factories;
        assert_eq!(f.load_error.as_deref(), Some("locked"));
        apply_update(&mut s, Update::Templates(Ok(Vec::new())));
        assert!(s.settings_ui.workspace.factories.load_error.is_none());
    }

    #[test]
    fn leaving_saves_a_valid_typed_threshold() {
        let mut s = AppState::default();
        flush(&mut s);
        assert!(s.outbox.is_empty());
        s.settings_ui.workspace.factories.silence_text = "45".into();
        flush(&mut s);
        assert_eq!(s.settings.get(SILENCE_KEY).map(String::as_str), Some("45"));
    }

    #[test]
    fn template_updates_drive_the_list_and_editor() {
        let mut s = AppState::default();
        apply_update(
            &mut s,
            Update::DefaultRecipe(Box::new(claudette::factory::recipe::default_recipe())),
        );
        let f = &s.settings_ui.workspace.factories;
        assert!(f.editing.as_ref().is_some_and(|e| e.original.is_none()));
        s.settings_ui.workspace.factories.saving = true;
        apply_update(
            &mut s,
            Update::TemplatesChanged {
                saved: true,
                result: Err("bad".into()),
            },
        );
        let f = &s.settings_ui.workspace.factories;
        assert!(!f.saving && f.editing.is_some());
        assert_eq!(f.save_error.as_deref(), Some("bad"));
        apply_update(
            &mut s,
            Update::TemplatesChanged {
                saved: true,
                result: Ok(Vec::new()),
            },
        );
        assert!(s.settings_ui.workspace.factories.editing.is_none());
        assert_eq!(
            s.settings_ui
                .workspace
                .factories
                .templates
                .as_ref()
                .map(Vec::len),
            Some(0)
        );
    }
}
