//! Unified portable export/import bundle for Bots, Workflows, Factory Recipe
//! Templates, and Factory Blueprints.
//!
//! Format (`claudette.bundle`, version 1):
//! ```json
//! {
//!   "schema": "claudette.bundle",
//!   "version": 1,
//!   "exported_at": "2026-12-29T21:56:11Z",
//!   "bots": [...],
//!   "workflows": [...],
//!   "recipe_templates": [...],
//!   "factories": [...]
//! }
//! ```
//!
//! Also leniently accepts single standalone objects (a single Bot, Workflow
//! Definition, RecipeTemplate, or FactoryBlueprint) on import.
//!
//! Security & portability guarantees:
//! - Machine-local identifiers (workspace IDs, session IDs, repo IDs, spend,
//!   run history) are never exported.
//! - Items are read one at a time. One that cannot be read is reported as an
//!   [`UnreadableItem`], and the rest still import.
//! - Every imported item is validated with its real core validator before
//!   mutating the database.
//! - Bots with elevated permissions (`edit` / `full`) and Factory Blueprints
//!   with standing permissions are flagged in [`BundleImportPreview`].
//! - Factory Blueprints are never auto-started on import; they are returned to
//!   the caller so the UI can open `SetupFactorySheet` pre-populated for review.

#[cfg(test)]
mod atomic_tests;
mod blueprint;
mod conflict;
#[cfg(test)]
mod default_recipe_tests;
mod export;
mod names;
mod saved_as;
#[cfg(test)]
mod saved_as_tests;

use std::collections::HashSet;
use std::fmt;

use chrono::Utc;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::bots::{self, Bot, BotPermission};
use crate::db::Database;
use crate::factory::recipe::{
    RecipeTemplate, load_recipe_templates, save_recipe_templates, validate_recipe,
};
use crate::factory::templates;
use crate::model::{DeliveryMode, FactoryPermissions, Recipe, RecipeAgent, TaskRisk};
use crate::workflow::Workflow;
use crate::workflow::catalog::{self as workflow_catalog};
use crate::workflow::format::{Definition as WorkflowDefinition, Step};

pub use conflict::NameHolder;
pub use export::{BotRow, WorkflowRow};
use names::{Naming, template_key};
use saved_as::Placer;
pub use saved_as::{Renames, SavedAs};

pub const BUNDLE_SCHEMA: &str = "claudette.bundle";
pub const BUNDLE_VERSION: u32 = 1;
pub const MAX_BUNDLE_BYTES: usize = 2 * 1024 * 1024;
/// Most items of one kind. Without it, the report on a small file of unreadable
/// items would be many times its size.
pub const MAX_BUNDLE_ITEMS: usize = 500;

/// A portable task definition inside a [`FactoryBlueprint`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryBlueprintTask {
    pub title: String,
    #[serde(default)]
    pub spec: String,
    #[serde(default = "default_routine")]
    pub risk: TaskRisk,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hot_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptance: Vec<String>,
    /// Positions (from 0) in the blueprint's `tasks` of those to finish first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<usize>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub out_of_scope: String,
    /// Ids of roles in the blueprint's recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implement_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_role: Option<String>,
}

fn default_routine() -> TaskRisk {
    TaskRisk::Routine
}

/// A portable blueprint of a Factory (stripped of machine-local IDs, spend,
/// and runtime history).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryBlueprint {
    pub name: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub delivery_mode: DeliveryMode,
    #[serde(default = "default_max_workers")]
    pub max_workers: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub permissions: FactoryPermissions,
    #[serde(default)]
    pub recipe: Recipe,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<FactoryBlueprintTask>,
}

fn default_max_workers() -> i64 {
    3
}

/// Portable bundle envelope holding any mix of Bots, Workflows, Factory Recipe
/// Templates, and Factory Blueprints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortableBundle {
    pub schema: String,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bots: Vec<Bot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflows: Vec<WorkflowDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipe_templates: Vec<RecipeTemplate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub factories: Vec<FactoryBlueprint>,
}

impl Default for PortableBundle {
    fn default() -> Self {
        Self {
            schema: BUNDLE_SCHEMA.to_string(),
            version: BUNDLE_VERSION,
            exported_at: Some(Utc::now().to_rfc3339()),
            bots: Vec::new(),
            workflows: Vec::new(),
            recipe_templates: Vec::new(),
            factories: Vec::new(),
        }
    }
}

/// Selection of items to include when exporting a bundle.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExportSelection {
    /// Exports the bot each handle resolves to. Use `bots` for a listed row,
    /// which another source may override.
    #[serde(default)]
    pub bot_handles: Vec<String>,
    #[serde(default)]
    pub bots: Vec<BotRow>,
    /// Exports the workflow each id resolves to, as `bot_handles` does.
    #[serde(default)]
    pub workflow_ids: Vec<String>,
    #[serde(default)]
    pub workflows: Vec<WorkflowRow>,
    #[serde(default)]
    pub recipe_template_names: Vec<String>,
    #[serde(default)]
    pub factory_ids: Vec<String>,
    /// Optional ad-hoc recipe template (e.g. from an active factory's RecipeDrawer).
    #[serde(default)]
    pub inline_recipe: Option<RecipeTemplate>,
    #[serde(default)]
    pub repository_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    Skip,
    Overwrite,
    #[default]
    Rename,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BotImportPreview {
    pub handle: String,
    pub name: String,
    pub permission: BotPermission,
    pub elevated_permission: bool,
    pub conflict: bool,
    /// What has its name already.
    pub conflict_with: Vec<NameHolder>,
    /// The ids of this bundle's workflows that name it. Under another name,
    /// it is not the bot they use.
    pub used_by: Vec<String>,
    /// The handle and name it gets instead of its own.
    pub saved_as: Renames,
    pub issues: Vec<String>,
    pub bot: Bot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowImportPreview {
    pub id: String,
    /// Without the end steps, as the Workflows page counts them.
    pub step_count: usize,
    pub conflict: bool,
    /// What has its name already.
    pub conflict_with: Vec<NameHolder>,
    /// The id and title it gets instead of its own.
    pub saved_as: Renames,
    pub issues: Vec<String>,
    pub definition: WorkflowDefinition,
}

/// How a template would change the recipe new factories start from: the first
/// saved template, or the built-in recipe when there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultRecipeChange {
    /// No template is saved, so this one would be the first.
    BecomesDefault,
    /// It has the first saved template's name. Overwriting changes the default.
    ReplacesDefault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecipeTemplateImportPreview {
    pub name: String,
    pub role_count: usize,
    pub has_workflow_lua: bool,
    pub conflict: bool,
    /// What has its name already.
    pub conflict_with: Vec<NameHolder>,
    pub default_change: Option<DefaultRecipeChange>,
    pub issues: Vec<String>,
    pub template: RecipeTemplate,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FactoryBlueprintImportPreview {
    pub name: String,
    pub goal: String,
    pub task_count: usize,
    pub has_workflow_lua: bool,
    pub elevated_permissions: Vec<String>,
    pub issues: Vec<String>,
    pub blueprint: FactoryBlueprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Bot,
    Workflow,
    RecipeTemplate,
    Factory,
}

impl ItemKind {
    fn label(self) -> &'static str {
        match self {
            Self::Bot => "bot",
            Self::Workflow => "workflow",
            Self::RecipeTemplate => "recipe template",
            Self::Factory => "factory blueprint",
        }
    }

    /// The field that names such an item.
    fn name_field(self) -> &'static str {
        match self {
            Self::Bot => "handle",
            Self::Workflow => "id",
            Self::RecipeTemplate | Self::Factory => "name",
        }
    }
}

/// An item that is not what its place in the bundle says, or is from a newer
/// version. It is never imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnreadableItem {
    pub kind: ItemKind,
    /// Its name as written, if it has one.
    pub name: Option<String>,
    /// Its place among the bundle's items of this kind, from 1.
    pub position: usize,
    pub issues: Vec<String>,
}

impl fmt::Display for UnreadableItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ", self.kind.label())?;
        match &self.name {
            Some(name) => write!(f, "{name:?}")?,
            None => write!(f, "number {}", self.position)?,
        }
        write!(f, ": {}", self.issues.join("; "))
    }
}

/// What could be read of a bundle, and what could not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedBundle {
    pub bundle: PortableBundle,
    pub unreadable: Vec<UnreadableItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BundleImportPreview {
    pub bots: Vec<BotImportPreview>,
    pub workflows: Vec<WorkflowImportPreview>,
    pub recipe_templates: Vec<RecipeTemplateImportPreview>,
    pub factories: Vec<FactoryBlueprintImportPreview>,
    pub unreadable: Vec<UnreadableItem>,
    /// Without the unreadable ones.
    pub total_items: usize,
    pub has_errors: bool,
    /// Repositories whose bots or workflows could not all be read, so an item
    /// with one of their names is not marked as a conflict.
    pub unreadable_repositories: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BundleImportOptions {
    #[serde(default)]
    pub conflict_resolution: ConflictResolution,
    /// Whether the import may change the recipe new factories start from.
    /// `false`: a template that would become the default is not imported, and
    /// one that would overwrite the default is imported as a copy. An import
    /// that would change it is refused without an answer.
    #[serde(default)]
    pub change_default_recipe: Option<bool>,
    #[serde(default = "default_true")]
    pub import_bots: bool,
    #[serde(default = "default_true")]
    pub import_workflows: bool,
    #[serde(default = "default_true")]
    pub import_recipe_templates: bool,
    #[serde(default = "default_true")]
    pub import_factories: bool,
    #[serde(default)]
    pub selected_bot_handles: Option<Vec<String>>,
    #[serde(default)]
    pub selected_workflow_ids: Option<Vec<String>>,
    #[serde(default)]
    pub selected_recipe_template_names: Option<Vec<String>>,
    #[serde(default)]
    pub selected_factory_names: Option<Vec<String>>,
}

fn default_true() -> bool {
    true
}

impl Default for BundleImportOptions {
    fn default() -> Self {
        Self {
            conflict_resolution: ConflictResolution::Rename,
            change_default_recipe: None,
            import_bots: true,
            import_workflows: true,
            import_recipe_templates: true,
            import_factories: true,
            selected_bot_handles: None,
            selected_workflow_ids: None,
            selected_recipe_template_names: None,
            selected_factory_names: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BundleImportResult {
    pub imported_bots: Vec<String>,
    pub skipped_bots: Vec<String>,
    pub imported_workflows: Vec<String>,
    pub skipped_workflows: Vec<String>,
    pub imported_recipe_templates: Vec<String>,
    pub skipped_recipe_templates: Vec<String>,
    pub factory_blueprints: Vec<FactoryBlueprint>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleError {
    Parse(String),
    UnsupportedVersion { found: String },
    UnsupportedSchema { found: String },
    Empty,
    NotFound(String),
    Invalid(String),
    Storage(String),
}

impl BundleError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Parse(_) => "bundle_parse_error",
            Self::UnsupportedVersion { .. } => "bundle_unsupported_version",
            Self::UnsupportedSchema { .. } => "bundle_unsupported_schema",
            Self::Empty => "bundle_empty",
            Self::NotFound(_) => "not_found",
            Self::Invalid(_) => "bundle_invalid",
            Self::Storage(_) => "config_invalid",
        }
    }
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "could not parse bundle JSON: {msg}"),
            Self::UnsupportedVersion { found } => {
                write!(
                    f,
                    "unsupported bundle version {found} (expected {BUNDLE_VERSION})"
                )
            }
            Self::UnsupportedSchema { found } => {
                write!(
                    f,
                    "unsupported bundle schema {found:?} (expected {BUNDLE_SCHEMA:?})"
                )
            }
            Self::Empty => write!(
                f,
                "bundle contains no bots, workflows, recipes, or factories"
            ),
            Self::NotFound(msg) => f.write_str(msg),
            Self::Invalid(msg) => f.write_str(msg),
            Self::Storage(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for BundleError {}

fn parse_error(e: serde_json::Error) -> BundleError {
    BundleError::Parse(e.to_string())
}

/// The readable items of `values`. The others go to `unreadable`.
fn read_items<T>(
    values: Vec<Value>,
    kind: ItemKind,
    unreadable: &mut Vec<UnreadableItem>,
    read: impl Fn(Value) -> Result<T, Vec<String>>,
) -> Vec<T> {
    let mut items = Vec::new();
    for (i, value) in values.into_iter().enumerate() {
        let name = value.get(kind.name_field()).and_then(Value::as_str);
        let name = name.filter(|n| !n.trim().is_empty()).map(str::to_string);
        match read(value) {
            Ok(item) => items.push(item),
            Err(issues) => unreadable.push(UnreadableItem {
                kind,
                name,
                position: i + 1,
                issues,
            }),
        }
    }
    items
}

fn read_typed<T: DeserializeOwned>(value: Value) -> Result<T, Vec<String>> {
    serde_json::from_value(value).map_err(|e| vec![e.to_string()])
}

/// A definition that reads but is not valid is returned: the preview names its
/// problems beside it.
fn read_workflow(value: Value) -> Result<WorkflowDefinition, Vec<String>> {
    serde_json::from_value(value.clone()).map_err(|e| match Workflow::from_value(value) {
        Err(errors) => errors.iter().map(ToString::to_string).collect(),
        Ok(_) => vec![e.to_string()],
    })
}

fn read_bot(value: Value) -> Result<Bot, Vec<String>> {
    let raw = serde_json::value::to_raw_value(&value).map_err(|e| vec![e.to_string()])?;
    let entry = bots::entry::parse(&raw);
    entry
        .bot
        .ok_or_else(|| entry.issues.iter().map(ToString::to_string).collect())
}

/// Read a bundle whose `schema` and `version` are known to fit.
fn read_envelope(obj: &Map<String, Value>) -> Result<ParsedBundle, BundleError> {
    /// The envelope with its items left as they are.
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        exported_at: Option<String>,
        #[serde(default)]
        bots: Vec<Value>,
        #[serde(default)]
        workflows: Vec<Value>,
        #[serde(default)]
        recipe_templates: Vec<Value>,
        #[serde(default)]
        factories: Vec<Value>,
    }
    for key in ["bots", "workflows", "recipe_templates", "factories"] {
        let count = obj.get(key).and_then(Value::as_array).map_or(0, Vec::len);
        if count > MAX_BUNDLE_ITEMS {
            return Err(BundleError::Invalid(format!(
                "the bundle has {count} items in `{key}`; the most is {MAX_BUNDLE_ITEMS}"
            )));
        }
    }
    let envelope = Envelope::deserialize(obj).map_err(parse_error)?;
    let mut unreadable = Vec::new();
    let out = &mut unreadable;
    let bundle = PortableBundle {
        exported_at: envelope.exported_at,
        bots: read_items(envelope.bots, ItemKind::Bot, out, read_bot),
        workflows: read_items(envelope.workflows, ItemKind::Workflow, out, read_workflow),
        recipe_templates: read_items(
            envelope.recipe_templates,
            ItemKind::RecipeTemplate,
            out,
            read_typed,
        ),
        factories: read_items(envelope.factories, ItemKind::Factory, out, read_typed),
        ..PortableBundle::default()
    };
    Ok(ParsedBundle { bundle, unreadable })
}

/// Parse a portable bundle JSON string, leniently normalizing single standalone
/// items (a single Bot, Workflow Definition, RecipeTemplate, or FactoryBlueprint).
pub fn parse_bundle(raw_json: &str) -> Result<ParsedBundle, BundleError> {
    if raw_json.len() > MAX_BUNDLE_BYTES {
        return Err(BundleError::Parse(format!(
            "input exceeds maximum size of {MAX_BUNDLE_BYTES} bytes"
        )));
    }
    let value: Value = serde_json::from_str(raw_json).map_err(parse_error)?;
    let Some(obj) = value.as_object() else {
        return Err(BundleError::Parse("expected a JSON object".into()));
    };

    // 1. Explicit bundle envelope
    if let Some(schema_val) = obj.get("schema") {
        let schema = schema_val
            .as_str()
            .ok_or_else(|| BundleError::Parse("`schema` must be a string".into()))?;
        if schema != BUNDLE_SCHEMA {
            return Err(BundleError::UnsupportedSchema {
                found: schema.to_string(),
            });
        }
        let version = obj.get("version").and_then(Value::as_u64);
        if version != Some(u64::from(BUNDLE_VERSION)) {
            return Err(BundleError::UnsupportedVersion {
                found: obj
                    .get("version")
                    .map_or_else(|| "none".to_string(), Value::to_string),
            });
        }
        return read_envelope(obj);
    }

    // 2. Implicit bundle envelope (has one of the plural bundle keys)
    if obj.contains_key("bots")
        || obj.contains_key("workflows")
        || obj.contains_key("recipe_templates")
        || obj.contains_key("factories")
    {
        return read_envelope(obj);
    }

    // A standalone item is read as a bundle of one.
    let bundle_of_one = |key: &str, item: Value| {
        let items = Value::Array(vec![item]);
        read_envelope(&Map::from_iter([(key.to_string(), items)]))
    };

    // 3. Standalone Workflow Definition (`steps` + `id` or `start`)
    if obj.contains_key("steps") && (obj.contains_key("id") || obj.contains_key("start")) {
        return bundle_of_one("workflows", value);
    }

    // 4. Standalone Bot (`handle`)
    if obj.contains_key("handle") {
        return bundle_of_one("bots", value);
    }

    // 5. Standalone FactoryBlueprint (`goal` + `recipe` or `tasks`)
    if obj.contains_key("goal") && obj.contains_key("recipe") {
        return bundle_of_one("factories", value);
    }

    // 6. Standalone RecipeTemplate (`name` + `recipe`)
    if obj.contains_key("name") && obj.contains_key("recipe") {
        return bundle_of_one("recipe_templates", value);
    }

    // 7. Bare Recipe (`roles`)
    if obj.contains_key("roles") {
        let recipe: Recipe = serde_json::from_value(value).map_err(parse_error)?;
        return Ok(ParsedBundle {
            bundle: PortableBundle {
                recipe_templates: vec![RecipeTemplate {
                    name: "Imported recipe".into(),
                    recipe,
                }],
                ..PortableBundle::default()
            },
            unreadable: Vec::new(),
        });
    }

    Err(BundleError::Parse(
        "JSON object is not a recognized Claudette bundle, bot, workflow, recipe, or factory blueprint"
            .into(),
    ))
}

/// Export selected items into a portable bundle.
pub fn export_bundle(
    db: &Database,
    selection: &ExportSelection,
) -> Result<PortableBundle, BundleError> {
    let mut bundle = PortableBundle {
        bots: export::bots(db, selection)?,
        workflows: export::workflows(db, selection)?,
        ..PortableBundle::default()
    };

    if !selection.recipe_template_names.is_empty() {
        let templates =
            load_recipe_templates(db).map_err(|e| BundleError::Storage(e.to_string()))?;
        for name in &selection.recipe_template_names {
            let tpl = templates.iter().find(|t| t.name == *name).ok_or_else(|| {
                BundleError::NotFound(format!("recipe template {name:?} not found"))
            })?;
            bundle.recipe_templates.push(tpl.clone());
        }
    }

    if let Some(inline) = &selection.inline_recipe {
        bundle.recipe_templates.push(inline.clone());
    }

    if !selection.factory_ids.is_empty() {
        for factory_id in &selection.factory_ids {
            let factory = db
                .get_factory(factory_id)
                .map_err(|e| BundleError::Storage(e.to_string()))?
                .ok_or_else(|| {
                    BundleError::NotFound(format!("factory {factory_id:?} not found"))
                })?;
            let tasks = db
                .list_factory_tasks(factory_id)
                .map_err(|e| BundleError::Storage(e.to_string()))?;
            bundle.factories.push(FactoryBlueprint {
                name: factory.name,
                goal: factory.goal,
                delivery_mode: factory.delivery_mode,
                max_workers: factory.max_workers,
                budget_usd: factory.budget_usd,
                permissions: factory.permissions,
                tasks: blueprint::exported_tasks(tasks, &factory.recipe),
                recipe: factory.recipe,
            });
        }
    }

    if bundle.bots.is_empty()
        && bundle.workflows.is_empty()
        && bundle.recipe_templates.is_empty()
        && bundle.factories.is_empty()
    {
        return Err(BundleError::Empty);
    }

    Ok(bundle)
}

fn elevated_factory_permissions(perms: &FactoryPermissions) -> Vec<String> {
    let mut out = Vec::new();
    if perms.push_branches {
        out.push("push_branches".into());
    }
    if perms.open_prs {
        out.push("open_prs".into());
    }
    if perms.mark_ready {
        out.push("mark_ready".into());
    }
    if perms.merge_after_approval {
        out.push("merge_after_approval".into());
    }
    if perms.auto_approve_tasks {
        out.push("auto_approve_tasks".into());
    }
    out
}

/// Validate a bundle JSON string and preview conflicts/warnings without writing
/// anything to the database.
pub fn preview_import(db: &Database, raw_json: &str) -> Result<BundleImportPreview, BundleError> {
    let ParsedBundle { bundle, unreadable } = parse_bundle(raw_json)?;

    let mut in_use = conflict::names_outside_app(db)?;
    in_use.add_app(db)?;
    // Without the names of the bundle's own items.
    let saved = in_use.clone();

    let saved_templates: Vec<String> = load_recipe_templates(db)
        .map_err(|e| BundleError::Storage(e.to_string()))?
        .iter()
        .map(|t| template_key(&t.name))
        .collect();
    let mut templates_seen = HashSet::new();
    let mut new_default_seen = false;

    let mut has_errors = !unreadable.is_empty();

    let workflows = &bundle.workflows;
    let used_by = |key: &str| -> Vec<String> {
        let using = workflows.iter().filter(|w| {
            w.steps.values().any(|step| match step {
                Step::Agents(step) => step
                    .agents
                    .iter()
                    .any(|a| bots::model::handle_key(a) == key),
                _ => false,
            })
        });
        using.map(|w| w.id.clone()).collect()
    };
    let mut bots_preview: Vec<BotImportPreview> = bundle
        .bots
        .into_iter()
        .map(|bot| {
            let issues: Vec<String> = bots::model::validate(&bot)
                .into_iter()
                .map(|i| i.to_string())
                .collect();
            if !issues.is_empty() {
                has_errors = true;
            }
            let key = bots::model::handle_key(&bot.handle);
            let conflict_with = in_use.bots.holders(&key);
            let used_by = used_by(&key);
            if issues.is_empty() {
                in_use.bots.add(key, NameHolder::Bundle);
            }
            let elevated = bot.permission.edits_files();
            BotImportPreview {
                handle: bot.handle.clone(),
                name: bot.name.clone(),
                permission: bot.permission,
                elevated_permission: elevated,
                conflict: !conflict_with.is_empty(),
                conflict_with,
                used_by,
                saved_as: Renames::default(),
                issues,
                bot,
            }
        })
        .collect();

    let mut workflows_preview: Vec<WorkflowImportPreview> = bundle
        .workflows
        .into_iter()
        .map(|def| {
            let issues: Vec<String> = workflow_catalog::validate_definition(&def)
                .into_iter()
                .map(|e| e.to_string())
                .collect();
            if !issues.is_empty() {
                has_errors = true;
            }
            let key = workflow_catalog::id_key(&def.id);
            let conflict_with = in_use.workflows.holders(&key);
            if issues.is_empty() {
                in_use.workflows.add(key, NameHolder::Bundle);
            }
            WorkflowImportPreview {
                id: def.id.clone(),
                step_count: def
                    .steps
                    .values()
                    .filter(|step| !matches!(step, Step::End(_)))
                    .count(),
                conflict: !conflict_with.is_empty(),
                conflict_with,
                saved_as: Renames::default(),
                issues,
                definition: def,
            }
        })
        .collect();

    preview_saved_as(&saved, &mut bots_preview, &mut workflows_preview);

    let templates_preview: Vec<RecipeTemplateImportPreview> = bundle
        .recipe_templates
        .into_iter()
        .map(|tpl| {
            let mut issues = Vec::new();
            if tpl.name.trim().is_empty() {
                issues.push("recipe template name cannot be empty".into());
            } else if let Err(e) = templates::clean_template_name(&tpl.name) {
                issues.push(e.to_string());
            }
            for issue in validate_recipe(&tpl.recipe) {
                if !issue.is_warning() {
                    issues.push(issue.to_string());
                }
            }
            if !issues.is_empty() {
                has_errors = true;
            }
            let key = template_key(&tpl.name);
            let mut conflict_with = Vec::new();
            if saved_templates.contains(&key) {
                conflict_with.push(NameHolder::App);
            }
            if templates_seen.contains(&key) {
                conflict_with.push(NameHolder::Bundle);
            }
            if issues.is_empty() {
                templates_seen.insert(key.clone());
            }
            let becomes_default =
                saved_templates.is_empty() && issues.is_empty() && !new_default_seen;
            new_default_seen |= becomes_default;
            let default_change = if becomes_default {
                Some(DefaultRecipeChange::BecomesDefault)
            } else if issues.is_empty() && saved_templates.first() == Some(&key) {
                Some(DefaultRecipeChange::ReplacesDefault)
            } else {
                None
            };
            let has_workflow_lua = tpl
                .recipe
                .workflow_lua
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            RecipeTemplateImportPreview {
                name: tpl.name.clone(),
                role_count: tpl.recipe.roles.len(),
                has_workflow_lua,
                conflict: !conflict_with.is_empty(),
                conflict_with,
                default_change,
                issues,
                template: tpl,
            }
        })
        .collect();

    let factories_preview: Vec<FactoryBlueprintImportPreview> = bundle
        .factories
        .into_iter()
        .map(|bp| {
            let mut issues = Vec::new();
            if bp.name.trim().is_empty() && bp.goal.trim().is_empty() {
                issues.push("factory blueprint must have a name or goal".into());
            }
            if bp.max_workers < 1 {
                issues.push("max_workers must be at least 1".into());
            }
            for issue in validate_recipe(&bp.recipe) {
                if !issue.is_warning() {
                    issues.push(issue.to_string());
                }
            }
            issues.extend(blueprint::plan_issues(&bp));
            if !issues.is_empty() {
                has_errors = true;
            }
            let has_workflow_lua = bp
                .recipe
                .workflow_lua
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            FactoryBlueprintImportPreview {
                name: bp.name.clone(),
                goal: bp.goal.clone(),
                task_count: bp.tasks.len(),
                has_workflow_lua,
                elevated_permissions: elevated_factory_permissions(&bp.permissions),
                issues,
                blueprint: bp,
            }
        })
        .collect();

    let total_items = bots_preview.len()
        + workflows_preview.len()
        + templates_preview.len()
        + factories_preview.len();

    if total_items == 0 && unreadable.is_empty() {
        return Err(BundleError::Empty);
    }

    Ok(BundleImportPreview {
        bots: bots_preview,
        workflows: workflows_preview,
        recipe_templates: templates_preview,
        factories: factories_preview,
        unreadable,
        total_items,
        has_errors,
        unreadable_repositories: in_use.unreadable,
    })
}

/// Fill in what each bot and workflow is saved as when all are imported.
fn preview_saved_as(
    saved: &conflict::InUse,
    bots: &mut [BotImportPreview],
    workflows: &mut [WorkflowImportPreview],
) {
    for policy in [ConflictResolution::Rename, ConflictResolution::Overwrite] {
        let pick = |renames: &mut Renames, value: Option<SavedAs>| match policy {
            ConflictResolution::Overwrite => renames.overwrite = value,
            _ => renames.rename = value,
        };
        let names: Vec<String> = bot_names(bots);
        let mut placer = Placer::bots(policy, saved, names.iter().map(String::as_str));
        for item in bots.iter_mut().filter(|item| item.issues.is_empty()) {
            let value = placer.renamed(&item.handle, Some(&item.name));
            pick(&mut item.saved_as, value);
        }
        let titles: Vec<String> = workflow_titles(workflows);
        let mut placer = Placer::workflows(policy, saved, titles.iter().map(String::as_str));
        for item in workflows.iter_mut().filter(|item| item.issues.is_empty()) {
            let value = placer.renamed(&item.id, item.definition.title.as_deref());
            pick(&mut item.saved_as, value);
        }
    }
}

/// The names of the bots that would be saved.
fn bot_names(bots: &[BotImportPreview]) -> Vec<String> {
    let valid = bots.iter().filter(|item| item.issues.is_empty());
    valid.map(|item| item.name.clone()).collect()
}

fn workflow_titles(workflows: &[WorkflowImportPreview]) -> Vec<String> {
    let valid = workflows.iter().filter(|item| item.issues.is_empty());
    valid
        .filter_map(|item| item.definition.title.clone())
        .collect()
}

/// Apply an import bundle using the caller's options and conflict resolution.
/// Factory Blueprints are validated and returned for interactive setup rather
/// than auto-started.
///
/// Invalid items are skipped with a warning. Everything else is saved together:
/// an error leaves the database as it was.
pub fn apply_import(
    db: &Database,
    raw_json: &str,
    options: &BundleImportOptions,
    lacks_commands: &dyn Fn(&RecipeAgent) -> bool,
) -> Result<BundleImportResult, BundleError> {
    let preview = preview_import(db, raw_json)?;
    let mut result = BundleImportResult::default();
    let storage = |e: &dyn fmt::Display| BundleError::Storage(e.to_string());
    let mut in_use = conflict::names_outside_app(db)?;
    let policy = options.conflict_resolution;
    // Taken before the write lock, as when a template is saved.
    let _templates = templates::lock();
    let tx = db.immediate_tx().map_err(|e| storage(&e))?;
    in_use.add_app(db)?;

    for item in &preview.unreadable {
        let (import, selected) = match item.kind {
            ItemKind::Bot => (options.import_bots, &options.selected_bot_handles),
            ItemKind::Workflow => (options.import_workflows, &options.selected_workflow_ids),
            ItemKind::RecipeTemplate => (
                options.import_recipe_templates,
                &options.selected_recipe_template_names,
            ),
            ItemKind::Factory => (options.import_factories, &options.selected_factory_names),
        };
        // The caller chose from the items the preview could read.
        if !import || selected.is_some() {
            continue;
        }
        let name = item
            .name
            .clone()
            .unwrap_or_else(|| item.position.to_string());
        match item.kind {
            ItemKind::Bot => result.skipped_bots.push(name),
            ItemKind::Workflow => result.skipped_workflows.push(name),
            ItemKind::RecipeTemplate => result.skipped_recipe_templates.push(name),
            ItemKind::Factory => {}
        }
        result.warnings.push(format!("Skipped unreadable {item}"));
    }

    // 1. Import bots
    if options.import_bots {
        let names = bot_names(&preview.bots);
        let mut placer = Placer::bots(policy, &in_use, names.iter().map(String::as_str));

        for item in preview.bots {
            if let Some(ref filter) = options.selected_bot_handles
                && !filter
                    .iter()
                    .any(|h| bots::model::handle_key(h) == bots::model::handle_key(&item.handle))
            {
                continue;
            }
            if !item.issues.is_empty() {
                result.skipped_bots.push(item.handle.clone());
                result.warnings.push(format!(
                    "Skipped invalid bot {:?}: {}",
                    item.handle,
                    item.issues.join("; ")
                ));
                continue;
            }
            let mut bot = item.bot;
            let Some(place) = placer.place(&bot.handle, Some(&bot.name)) else {
                result.skipped_bots.push(bot.handle);
                continue;
            };
            let handle = place.id;
            bot.handle = handle.clone();
            bot.name = place.title.unwrap_or_default();
            for warning in bots::model::check_command_native(&bot, lacks_commands) {
                result.warnings.push(format!("Bot {handle:?}: {warning}"));
            }
            bots::store::put_in_tx(db, &bot).map_err(|e| storage(&e))?;
            result.imported_bots.push(handle);
        }
    }

    // 2. Import workflows
    if options.import_workflows {
        let titles = workflow_titles(&preview.workflows);
        let mut placer = Placer::workflows(policy, &in_use, titles.iter().map(String::as_str));

        for item in preview.workflows {
            if let Some(ref filter) = options.selected_workflow_ids
                && !filter
                    .iter()
                    .any(|id| workflow_catalog::id_key(id) == workflow_catalog::id_key(&item.id))
            {
                continue;
            }
            if !item.issues.is_empty() {
                result.skipped_workflows.push(item.id.clone());
                result.warnings.push(format!(
                    "Skipped invalid workflow {:?}: {}",
                    item.id,
                    item.issues.join("; ")
                ));
                continue;
            }
            let mut def = item.definition;
            let Some(place) = placer.place(&def.id, def.title.as_deref()) else {
                result.skipped_workflows.push(def.id);
                continue;
            };
            let id = place.id;
            def.id = id.clone();
            def.title = place.title;
            workflow_catalog::put_in_tx(db, &def).map_err(|e| storage(&e))?;
            result.imported_workflows.push(id);
        }
    }

    // 3. Import recipe templates
    if options.import_recipe_templates && !preview.recipe_templates.is_empty() {
        let mut saved = load_recipe_templates(db).map_err(|e| storage(&e))?;
        let mut naming = Naming::templates(policy, saved.iter().map(|t| t.name.as_str()));

        for item in preview.recipe_templates {
            if let Some(ref filter) = options.selected_recipe_template_names
                && !filter
                    .iter()
                    .any(|n| template_key(n) == template_key(&item.name))
            {
                continue;
            }
            if !item.issues.is_empty() {
                result.skipped_recipe_templates.push(item.name.clone());
                result.warnings.push(format!(
                    "Skipped invalid recipe template {:?}: {}",
                    item.name,
                    item.issues.join("; ")
                ));
                continue;
            }
            let mut tpl = item.template;
            let changes_default = match saved.first() {
                None => true,
                Some(first) => {
                    policy == ConflictResolution::Overwrite
                        && template_key(&first.name) == template_key(&tpl.name)
                }
            };
            let keep_default = changes_default
                && !options.change_default_recipe.ok_or_else(|| {
                    BundleError::Invalid(format!(
                        "importing the recipe template {:?} would change the recipe new \
                         factories start from; choose whether to change it or keep it",
                        tpl.name
                    ))
                })?;
            if saved.is_empty() && keep_default {
                result.warnings.push(format!(
                    "Skipped recipe template {:?}: new factories would start from it",
                    tpl.name
                ));
                result.skipped_recipe_templates.push(tpl.name);
                continue;
            }
            let place = if keep_default {
                Some(naming.place_copy(&tpl.name))
            } else {
                naming.place(tpl.name.trim())
            };
            let Some(name) = place else {
                result.skipped_recipe_templates.push(tpl.name);
                continue;
            };
            tpl.name = name.clone();
            result.imported_recipe_templates.push(name);
            let key = template_key(&tpl.name);
            match saved.iter_mut().find(|t| template_key(&t.name) == key) {
                Some(slot) => *slot = tpl,
                None => saved.push(tpl),
            }
        }

        if !result.imported_recipe_templates.is_empty() {
            save_recipe_templates(db, &saved).map_err(|e| storage(&e))?;
        }
    }
    tx.commit().map_err(|e| storage(&e))?;

    // 4. Return valid factory blueprints for interactive setup (never auto-started)
    if options.import_factories {
        for item in preview.factories {
            if let Some(ref filter) = options.selected_factory_names
                && !filter.iter().any(|n| n == &item.name)
            {
                continue;
            }
            if !item.issues.is_empty() {
                result.warnings.push(format!(
                    "Skipped invalid factory blueprint {:?}: {}",
                    item.name,
                    item.issues.join("; ")
                ));
                continue;
            }
            result.factory_blueprints.push(item.blueprint);
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::recipe::default_recipe;
    use crate::model::{PromptSource, Repository, Workspace};

    fn sample_bot(handle: &str, permission: BotPermission) -> Bot {
        Bot {
            handle: handle.into(),
            name: format!("Bot {handle}"),
            instructions: PromptSource {
                inline: Some("Review code carefully.".into()),
                ..PromptSource::default()
            },
            permission,
            ..Bot::default()
        }
    }

    #[test]
    fn round_trip_full_bundle_with_bots_workflows_templates_and_factories() {
        let db = Database::open_in_memory().unwrap();
        let no_lack = |_: &RecipeAgent| false;

        bots::store::create(&db, sample_bot("sec-bot", BotPermission::Review), &no_lack).unwrap();

        let mut wf = workflow_catalog::builtin_workflows().remove(0);
        wf.id = "team-pr-flow".into();
        workflow_catalog::create(&db, wf).unwrap();

        let mut recipe = default_recipe();
        recipe.workflow_lua = Some("return { guidance = 'Extra strict' }".into());
        save_recipe_templates(
            &db,
            &[RecipeTemplate {
                name: "Strict Rust".into(),
                recipe: recipe.clone(),
            }],
        )
        .unwrap();

        // Create a live factory + task to export as a blueprint.
        let repo = Repository {
            id: "repo-1".into(),
            path: "/tmp/app".into(),
            name: "app".into(),
            path_slug: "app".into(),
            icon: None,
            created_at: "2026-12-29T00:00:00Z".into(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();
        let ws = Workspace {
            id: "ws-lead-1".into(),
            repository_id: repo.id.clone(),
            name: "lead-ws".into(),
            branch_name: "factory/lead".into(),
            worktree_path: Some("/tmp/app-wt".into()),
            status: crate::model::WorkspaceStatus::Active,
            agent_status: crate::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: "2026-12-29T00:00:00Z".into(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: crate::model::CodeTrust::Untrusted,
        };
        db.insert_workspace(&ws).unwrap();
        let factory = crate::model::Factory {
            id: "f-live-1".into(),
            repository_id: repo.id.clone(),
            lead_workspace_id: ws.id.clone(),
            lead_session_id: Some("sess-secret".into()),
            name: "Auth Refactor".into(),
            goal: "Migrate auth middleware".into(),
            recipe: recipe.clone(),
            permissions: FactoryPermissions {
                push_branches: true,
                open_prs: true,
                mark_ready: false,
                merge_after_approval: false,
                auto_approve_tasks: false,
            },
            max_workers: 2,
            budget_usd: Some(15.0),
            status: crate::model::FactoryStatus::Paused,
            next_decision_seq: 1,
            created_at: "2026-12-29T00:00:00Z".into(),
            updated_at: "2026-12-29T00:00:00Z".into(),
            delivery_mode: DeliveryMode::IntegrationBranch,
            integration_branch: Some("factory/auth".into()),
            pr_number: None,
            pr_url: None,
        };
        db.insert_factory(&factory).unwrap();
        let task = crate::model::FactoryTask {
            id: "t-1".into(),
            factory_id: factory.id.clone(),
            title: "Audit token parsing".into(),
            spec: "Check edge cases".into(),
            acceptance: vec!["All tests pass".into()],
            out_of_scope: String::new(),
            stage: crate::model::TaskStage::Backlog,
            blocked_reason: None,
            risk: TaskRisk::Risky,
            depends_on: Vec::new(),
            hot_files: vec!["src/auth.rs".into()],
            workspace_id: None,
            issue_number: None,
            issue_url: None,
            pr_number: None,
            pr_url: None,
            implement_role: None,
            review_role: None,
            sort_order: 0,
            created_at: "2026-12-29T00:00:00Z".into(),
            updated_at: "2026-12-29T00:00:00Z".into(),
        };
        db.insert_factory_task(&task).unwrap();

        let exported = export_bundle(
            &db,
            &ExportSelection {
                bot_handles: vec!["sec-bot".into()],
                workflow_ids: vec!["team-pr-flow".into()],
                recipe_template_names: vec!["Strict Rust".into()],
                factory_ids: vec!["f-live-1".into()],
                ..ExportSelection::default()
            },
        )
        .unwrap();

        let json = serde_json::to_string_pretty(&exported).unwrap();
        // Ensure machine-local IDs are never leaked in the exported JSON.
        assert!(!json.contains("sess-secret"));
        assert!(!json.contains(&ws.id));
        assert!(!json.contains("f-live-1"));

        // Import into a fresh database.
        let target_db = Database::open_in_memory().unwrap();
        let preview = preview_import(&target_db, &json).unwrap();
        assert!(!preview.has_errors);
        assert_eq!(preview.total_items, 4);
        assert_eq!(preview.bots.len(), 1);
        assert_eq!(preview.workflows.len(), 1);
        assert_eq!(preview.recipe_templates.len(), 1);
        assert!(preview.recipe_templates[0].has_workflow_lua);
        assert_eq!(preview.factories.len(), 1);
        assert_eq!(preview.factories[0].task_count, 1);
        assert_eq!(
            preview.factories[0].elevated_permissions,
            vec!["push_branches", "open_prs"]
        );

        let options = BundleImportOptions {
            change_default_recipe: Some(true),
            ..BundleImportOptions::default()
        };
        let applied = apply_import(&target_db, &json, &options, &no_lack).unwrap();
        assert_eq!(applied.imported_bots, vec!["sec-bot"]);
        assert_eq!(applied.imported_workflows, vec!["team-pr-flow"]);
        assert_eq!(applied.imported_recipe_templates, vec!["Strict Rust"]);
        assert_eq!(applied.factory_blueprints.len(), 1);

        // Re-importing with Rename creates distinct copies.
        let renamed = apply_import(
            &target_db,
            &json,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Rename,
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(renamed.imported_bots, vec!["sec-bot-imported"]);
        assert_eq!(renamed.imported_workflows, vec!["team-pr-flow-imported"]);
        assert_eq!(
            renamed.imported_recipe_templates,
            vec!["Strict Rust (imported)"]
        );
    }

    #[test]
    fn leniently_parses_single_standalone_workflow_json() {
        let db = Database::open_in_memory().unwrap();
        let wf = workflow_catalog::builtin_workflows().remove(0);
        let raw = serde_json::to_string(&wf).unwrap();
        let preview = preview_import(&db, &raw).unwrap();
        assert_eq!(preview.workflows.len(), 1);
        assert_eq!(preview.workflows[0].id, wf.id);
        assert!(!preview.has_errors);
    }

    #[test]
    fn flags_elevated_bot_permissions_in_preview() {
        let db = Database::open_in_memory().unwrap();
        let bot = sample_bot("writer", BotPermission::Standard);
        let raw = serde_json::to_string(&bot).unwrap();
        let preview = preview_import(&db, &raw).unwrap();
        assert_eq!(preview.bots.len(), 1);
        assert!(preview.bots[0].elevated_permission);
    }

    /// Exported by the version before titles.
    const OLD_BUNDLE: &str = r#"{
        "schema": "claudette.bundle", "version": 1, "exported_at": "2026-12-29T21:56:11Z",
        "bots": [{ "format_version": 1, "handle": "old-bot", "name": "Old", "picture": null,
            "purpose": "", "instructions": { "skill": null, "command": null,
            "inline": "Look.", "builtin": null, "append": null }, "agent": {}, "fallback": [],
            "permission": "review", "answer_format": "text", "timeout_minutes": null }],
        "workflows": [OLD_WORKFLOW]
    }"#;

    fn old_bundle() -> String {
        let workflow = include_str!("workflow/tests/before_titles.json");
        OLD_BUNDLE.replace("OLD_WORKFLOW", workflow)
    }

    fn import(db: &Database, raw: &str) -> BundleImportResult {
        apply_import(db, raw, &BundleImportOptions::default(), &|_| false).unwrap()
    }

    #[test]
    fn a_bundle_exported_before_titles_still_imports() {
        let db = Database::open_in_memory().unwrap();
        let preview = preview_import(&db, &old_bundle()).unwrap();
        assert!(!preview.has_errors, "{preview:?}");
        let result = import(&db, &old_bundle());
        assert_eq!(result.imported_bots, ["old-bot"]);
        assert_eq!(result.imported_workflows, ["old-flow"]);
        assert_eq!(result.warnings, [""; 0]);
    }

    #[test]
    fn titles_survive_export_and_import() {
        let db = Database::open_in_memory().unwrap();
        let mut def = workflow_catalog::builtin_workflows().remove(0);
        def.id = "titled".into();
        workflow_catalog::create(&db, def.clone()).unwrap();
        let selection = ExportSelection {
            workflow_ids: vec!["titled".into()],
            ..ExportSelection::default()
        };
        let raw = serde_json::to_string(&export_bundle(&db, &selection).unwrap()).unwrap();
        let target = Database::open_in_memory().unwrap();
        import(&target, &raw);
        let imported = workflow_catalog::get(&target, None, "titled").unwrap();
        assert_eq!(imported.definition, Some(def.clone()));

        // Also under a new name, for a workflow with a time limit.
        for step in def.steps.values_mut() {
            if let Step::Command(step) = step {
                step.timeout_minutes = Some(45);
            }
        }
        assert!(def.steps.values().any(|s| matches!(s, Step::Command(_))));
        let raw = serde_json::json!({ "workflows": [def] }).to_string();
        assert_eq!(
            import(&target, &raw).imported_workflows,
            ["titled-imported"]
        );
        def.id = "titled-imported".into();
        def.title = def.title.map(|title| format!("{title} (imported)"));
        let renamed = workflow_catalog::get(&target, None, &def.id).unwrap();
        assert_eq!(renamed.definition, Some(def));
    }

    #[test]
    fn items_that_cannot_be_read_are_named_and_the_rest_import() {
        let db = Database::open_in_memory().unwrap();
        let mut bundle: Value = serde_json::from_str(&old_bundle()).unwrap();
        let old = bundle["workflows"][0].clone();
        let mut misspelt = old.clone();
        misspelt["id"] = "misspelt".into();
        misspelt["steps"]["fix"]["max_round"] = 2.into();
        let mut newer = old.clone();
        newer["id"] = "newer".into();
        newer["steps"]["fix"]["type"] = "teleport".into();
        bundle["workflows"] = Value::Array(vec![misspelt, old, newer, 7.into()]);
        let good = bundle["bots"][0].clone();
        let mut bad = good.clone();
        bad["handle"] = "bad-bot".into();
        bad["permission"] = "root".into();
        bundle["bots"] = Value::Array(vec![bad, good]);
        bundle["recipe_templates"] = serde_json::json!([{ "name": "Broken", "recipe": 1 }]);
        bundle["factories"] = serde_json::json!([{ "name": "Plant", "goal": 1 }]);
        let raw = bundle.to_string();

        let preview = preview_import(&db, &raw).unwrap();
        assert!(preview.has_errors);
        assert_eq!(preview.total_items, 2);
        let unreadable: Vec<_> = preview
            .unreadable
            .iter()
            .map(|item| (item.kind, item.name.as_deref(), item.position))
            .collect();
        assert_eq!(
            unreadable,
            [
                (ItemKind::Bot, Some("bad-bot"), 1),
                (ItemKind::Workflow, Some("misspelt"), 1),
                (ItemKind::Workflow, Some("newer"), 3),
                (ItemKind::Workflow, None, 4),
                (ItemKind::RecipeTemplate, Some("Broken"), 1),
                (ItemKind::Factory, Some("Plant"), 1),
            ]
        );
        assert!(preview.unreadable[1].issues[0].contains("max_round"));
        assert!(preview.unreadable[2].issues[0].contains("teleport"));

        let result = import(&db, &raw);
        assert_eq!(result.imported_bots, ["old-bot"]);
        assert_eq!(result.imported_workflows, ["old-flow"]);
        assert_eq!(result.skipped_bots, ["bad-bot"]);
        assert_eq!(result.skipped_workflows, ["misspelt", "newer", "4"]);
        assert_eq!(result.skipped_recipe_templates, ["Broken"]);
        assert_eq!(result.warnings.len(), 6);
        assert!(result.warnings[0].contains("\"bad-bot\""));
        assert!(result.warnings[3].contains("workflow number 4"));
    }

    #[test]
    fn a_bundle_has_a_most_of_items_of_each_kind() {
        let db = Database::open_in_memory().unwrap();
        for key in ["bots", "workflows", "recipe_templates", "factories"] {
            let of = |count| serde_json::json!({ key: vec![0; count] }).to_string();
            let preview = preview_import(&db, &of(MAX_BUNDLE_ITEMS)).unwrap();
            assert_eq!(preview.unreadable.len(), MAX_BUNDLE_ITEMS);
            let refused = preview_import(&db, &of(MAX_BUNDLE_ITEMS + 1)).unwrap_err();
            assert!(refused.to_string().contains(key), "{refused}");
        }
    }

    #[test]
    fn a_single_unreadable_workflow_is_named_too() {
        let db = Database::open_in_memory().unwrap();
        let raw = r#"{ "version": 2, "id": "next", "steps": { "a": { "type": "warp" } } }"#;
        let preview = preview_import(&db, raw).unwrap();
        assert_eq!(preview.total_items, 0);
        assert_eq!(preview.unreadable[0].name.as_deref(), Some("next"));
        assert!(preview.unreadable[0].issues[0].contains("version 2"));
        assert_eq!(import(&db, raw).imported_workflows, [""; 0]);
    }
}
