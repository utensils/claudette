//! Settings → Repositories → Required inputs:
//! the per-repository schema of values a new workspace must supply, each
//! an environment variable in the workspace session.
//!
//! Rows keep every type's extras so switching type does not lose what was
//! typed; [`build_schema`] trims them to the wire shape. Saves go through
//! `RepoAction::SaveRequiredInputs` when a field loses focus, a choice
//! changes or a row is removed (React debounces keystrokes instead), and
//! follow the same rules: untouched new rows are dropped, a row whose key
//! was cleared mid-rename holds the save (so the field is not deleted),
//! and the first invalid row or duplicate name is shown instead of saving.

use claudette::model::{RepositoryInputField, validate_input_key};
use egui::{Id, Ui};

use super::kit::{self, s_t};
use crate::i18n::tf;
use crate::repo_ops::RepoAction;
use crate::state::{Action, AppState};
use crate::views::Cx;
use crate::views::settings::widgets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputType {
    String,
    Number,
    Boolean,
}

impl InputType {
    fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "number" => Self::Number,
            "boolean" => Self::Boolean,
            _ => Self::String,
        }
    }
}

/// `EditorRow`.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorRow {
    pub row_id: u64,
    pub key: String,
    pub ty: InputType,
    pub label: String,
    pub description: String,
    pub placeholder: String,
    pub default_bool: bool,
    pub default_string: String,
    pub default_number: String,
    pub min: String,
    pub max: String,
    pub required: bool,
}

pub fn blank_row(row_id: u64) -> EditorRow {
    EditorRow {
        row_id,
        key: String::new(),
        ty: InputType::String,
        label: String::new(),
        description: String::new(),
        placeholder: String::new(),
        default_bool: false,
        default_string: String::new(),
        default_number: String::new(),
        min: String::new(),
        max: String::new(),
        required: true,
    }
}

/// `isPristinePlaceholder`: a new row the user has not touched.
pub fn is_pristine_placeholder(r: &EditorRow) -> bool {
    [
        &r.key,
        &r.label,
        &r.description,
        &r.placeholder,
        &r.default_string,
        &r.default_number,
        &r.min,
        &r.max,
    ]
    .iter()
    .all(|s| s.trim().is_empty())
        && r.ty == InputType::String
        && !r.default_bool
        && r.required
}

fn fmt_num(n: f64) -> String {
    // JS `String(n)`: integers without a fraction.
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

/// `rowFromField`.
pub fn row_from_field(row_id: u64, f: &RepositoryInputField) -> EditorRow {
    let mut r = blank_row(row_id);
    match f {
        RepositoryInputField::Boolean {
            key,
            label,
            description,
            default,
            required,
        } => {
            (r.key, r.label, r.required) = (key.clone(), label.clone(), *required);
            r.description = description.clone().unwrap_or_default();
            r.ty = InputType::Boolean;
            r.default_bool = default.unwrap_or(false);
        }
        RepositoryInputField::String {
            key,
            label,
            description,
            default,
            placeholder,
            required,
        } => {
            (r.key, r.label, r.required) = (key.clone(), label.clone(), *required);
            r.description = description.clone().unwrap_or_default();
            r.default_string = default.clone().unwrap_or_default();
            r.placeholder = placeholder.clone().unwrap_or_default();
        }
        RepositoryInputField::Number {
            key,
            label,
            description,
            default,
            min,
            max,
            required,
            ..
        } => {
            (r.key, r.label, r.required) = (key.clone(), label.clone(), *required);
            r.description = description.clone().unwrap_or_default();
            r.ty = InputType::Number;
            r.default_number = default.map(fmt_num).unwrap_or_default();
            r.min = min.map(fmt_num).unwrap_or_default();
            r.max = max.map(fmt_num).unwrap_or_default();
        }
    }
    r
}

/// `Number(s)` for a number input: blank is `None`; anything that is not a
/// finite number is an error.
fn parse_optional(s: &str) -> Result<Option<f64>, ()> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(None);
    }
    t.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .map(Some)
        .ok_or(())
}

fn non_empty(s: &str) -> Option<String> {
    Some(s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `rowToField`: the wire shape, or why the row cannot be saved yet.
pub fn row_to_field(r: &EditorRow) -> Result<RepositoryInputField, String> {
    let key = r.key.trim().to_string();
    validate_input_key(&key)?;
    let label = non_empty(&r.label).unwrap_or_else(|| key.clone());
    let description = non_empty(&r.description);
    Ok(match r.ty {
        InputType::Boolean => RepositoryInputField::Boolean {
            key,
            label,
            description,
            default: Some(r.default_bool),
            required: r.required,
        },
        InputType::String => RepositoryInputField::String {
            key,
            label,
            description,
            default: non_empty(&r.default_string),
            placeholder: non_empty(&r.placeholder),
            required: r.required,
        },
        InputType::Number => {
            let err = |k: &'static str| tf("settings", k, &[("label", &label)]);
            let default = parse_optional(&r.default_number)
                .map_err(|_| err("required_inputs_error_default_number"))?;
            let min =
                parse_optional(&r.min).map_err(|_| err("required_inputs_error_min_number"))?;
            let max =
                parse_optional(&r.max).map_err(|_| err("required_inputs_error_max_number"))?;
            if let (Some(lo), Some(hi)) = (min, max)
                && lo > hi
            {
                return Err(err("required_inputs_error_min_max"));
            }
            RepositoryInputField::Number {
                key,
                label,
                description,
                default,
                min,
                max,
                step: None,
                unit: None,
                required: r.required,
            }
        }
    })
}

/// `flushSave`'s checks: `Ok(None)` holds the save (a key cleared
/// mid-rename), `Ok(Some(schema))` saves, `Err` shows the first problem.
pub fn build_schema(rows: &[EditorRow]) -> Result<Option<Vec<RepositoryInputField>>, String> {
    let candidates: Vec<&EditorRow> = rows
        .iter()
        .filter(|r| !is_pristine_placeholder(r))
        .collect();
    if candidates.iter().any(|r| r.key.trim().is_empty()) {
        return Ok(None);
    }
    let mut seen = std::collections::HashSet::new();
    let mut fields = Vec::new();
    for r in candidates {
        let f = row_to_field(r)?;
        if !seen.insert(f.key().to_string()) {
            return Err(tf(
                "settings",
                "required_inputs_error_duplicate",
                &[("name", &f.key())],
            ));
        }
        fields.push(f);
    }
    Ok(Some(fields))
}

/// Editor state for the repository page being shown.
#[derive(Debug, Default)]
pub struct RequiredInputsUi {
    repo_id: Option<String>,
    rows: Vec<EditorRow>,
    /// The rows as last loaded or sent.
    saved_rows: Vec<EditorRow>,
    next_id: u64,
    error: Option<String>,
}

impl RequiredInputsUi {
    /// Load `schema` for `repo_id` (switching repos, or the page mounting).
    pub fn load(&mut self, repo_id: &str, schema: Option<&[RepositoryInputField]>) {
        self.repo_id = Some(repo_id.to_string());
        self.rows = schema
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(i, f)| row_from_field(i as u64, f))
            .collect();
        self.saved_rows = self.rows.clone();
        self.next_id = self.rows.len() as u64;
        self.error = None;
    }

    pub fn remount(&mut self) {
        self.repo_id = None;
    }

    fn add_row(&mut self) {
        self.rows.push(blank_row(self.next_id));
        self.next_id += 1;
    }

    /// The save to send now, if the rows are savable.
    fn flush(&mut self) -> Option<Action> {
        let repo_id = self.repo_id.clone()?;
        match build_schema(&self.rows) {
            Ok(Some(schema)) => {
                self.error = None;
                self.saved_rows = self.rows.clone();
                Some(Action::Repo(RepoAction::SaveRequiredInputs {
                    repo_id,
                    schema,
                }))
            }
            Ok(None) => None,
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
}

/// Save edits still in a field when the page is left.
pub(super) fn flush(s: &mut AppState) {
    let ed = &mut s.settings_ui.agents.required;
    if ed.rows != ed.saved_rows
        && let Some(a) = ed.flush()
    {
        s.act(a);
    }
}

/// The backend answered a save (`RepoUpdate::RequiredInputsSaved`).
pub fn on_saved(s: &mut AppState, repo_id: &str, error: Option<String>) {
    let ui = &mut s.settings_ui.agents.required;
    if ui.repo_id.as_deref() == Some(repo_id) {
        ui.error = error;
    } else if let Some(e) = error {
        s.toasts.push(crate::backend::ToastKind::Error, e);
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo_id: &str) {
    let t = cx.t;
    if s.settings_ui.agents.required.repo_id.as_deref() != Some(repo_id) {
        let schema = s.repo(repo_id).and_then(|r| r.required_inputs.clone());
        s.settings_ui
            .agents
            .required
            .load(repo_id, schema.as_deref());
    }
    let mut save = false;
    let mut remove = None;
    let ed = &mut s.settings_ui.agents.required;
    kit::field_group(ui, t, |ui| {
        kit::field_label(ui, t, s_t("required_inputs_label"));
        kit::hint(ui, t, s_t("required_inputs_description"));
        ui.add_space(8.0);
        if ed.rows.is_empty() {
            kit::hint(ui, t, s_t("required_inputs_empty"));
        }
        let types = [
            (
                InputType::String.as_str(),
                s_t("required_inputs_type_string"),
            ),
            (
                InputType::Number.as_str(),
                s_t("required_inputs_type_number"),
            ),
            (
                InputType::Boolean.as_str(),
                s_t("required_inputs_type_boolean"),
            ),
        ];
        for row in ed.rows.iter_mut() {
            let id = |k: &str| Id::unique(("required-input", repo_id, row.row_id, k.to_string()));
            let w = ui.available_width();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let key_w = (w - 150.0 - 40.0).max(120.0);
                save |= widgets::text_field(ui, t, id("key"), &mut row.key, "EXAMPLE_ENV", key_w)
                    .on_hover_text(s_t("required_inputs_name_aria"))
                    .lost_focus();
                let picked = crate::views::settings::a11y::next(
                    ui,
                    egui::accesskit::Role::ComboBox,
                    s_t("required_inputs_type_aria"),
                    |ui| widgets::select(ui, t, id("type"), row.ty.as_str(), &types, 130.0),
                );
                if let Some(v) = picked {
                    row.ty = InputType::parse(v);
                    save = true;
                }
                if kit::button(ui, t, "×", true)
                    .on_hover_text(s_t("required_inputs_remove"))
                    .clicked()
                {
                    remove = Some(row.row_id);
                }
            });
            let key = row.key.trim();
            if !key.is_empty()
                && let Err(e) = validate_input_key(key)
            {
                kit::error(ui, t, &e);
            }
            ui.add_space(6.0);
            let r = widgets::text_field(
                ui,
                t,
                id("label"),
                &mut row.label,
                s_t("required_inputs_label_placeholder"),
                w,
            );
            crate::views::settings::a11y::label(ui.ctx(), r.id, s_t("required_inputs_label_aria"));
            save |= r.lost_focus();
            ui.add_space(6.0);
            let r = widgets::text_field(
                ui,
                t,
                id("desc"),
                &mut row.description,
                s_t("required_inputs_description_placeholder"),
                w,
            );
            crate::views::settings::a11y::label(
                ui.ctx(),
                r.id,
                s_t("required_inputs_description_aria"),
            );
            save |= r.lost_focus();
            ui.add_space(6.0);
            match row.ty {
                InputType::String => {
                    let r = widgets::text_field(
                        ui,
                        t,
                        id("placeholder"),
                        &mut row.placeholder,
                        s_t("required_inputs_placeholder_placeholder"),
                        w,
                    );
                    crate::views::settings::a11y::label(
                        ui.ctx(),
                        r.id,
                        s_t("required_inputs_placeholder_aria"),
                    );
                    save |= r.lost_focus();
                }
                InputType::Number => {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let fw = (w - 16.0) / 3.0;
                        for (k, buf, hint, aria) in [
                            (
                                "min",
                                &mut row.min,
                                "required_inputs_min_placeholder",
                                "required_inputs_min_aria",
                            ),
                            (
                                "max",
                                &mut row.max,
                                "required_inputs_max_placeholder",
                                "required_inputs_max_aria",
                            ),
                            (
                                "default",
                                &mut row.default_number,
                                "required_inputs_default_placeholder",
                                "required_inputs_default_aria",
                            ),
                        ] {
                            let r = widgets::text_field(ui, t, id(k), buf, s_t(hint), fw);
                            crate::views::settings::a11y::label(ui.ctx(), r.id, s_t(aria));
                            save |= r.lost_focus();
                        }
                    });
                }
                InputType::Boolean => {
                    if kit::checkbox(
                        ui,
                        t,
                        row.default_bool,
                        s_t("required_inputs_default_enabled"),
                        true,
                    ) {
                        row.default_bool = !row.default_bool;
                        save = true;
                    }
                }
            }
            // Booleans always carry a value, so "required" is not offered.
            if row.ty != InputType::Boolean {
                ui.add_space(6.0);
                if kit::checkbox(
                    ui,
                    t,
                    row.required,
                    s_t("required_inputs_required_at_creation"),
                    true,
                ) {
                    row.required = !row.required;
                    save = true;
                }
            }
            ui.add_space(12.0);
        }
        if let Some(e) = ed.error.as_deref() {
            kit::error(ui, t, e);
        }
        if kit::button(ui, t, s_t("required_inputs_add"), true).clicked() {
            // No save: a fresh row is a placeholder until it is edited.
            ed.add_row();
        }
    });
    if let Some(row_id) = remove {
        ed.rows.retain(|r| r.row_id != row_id);
        save = true;
    }
    if save && let Some(a) = ed.flush() {
        s.act(a);
    }
}

#[cfg(test)]
#[path = "required_inputs_tests.rs"]
mod tests;
