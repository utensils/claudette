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
//! - Every imported item is validated with its real core validator before
//!   mutating the database, and all writes commit atomically in one SQLite
//!   transaction under the recipe templates lock.
//! - Bots with elevated permissions (`edit` / `full`), workflows with command
//!   steps, built-in/repository conflicts, and default-recipe impacts are
//!   surfaced in [`BundleImportPreview`].
//! - Unreadable items are named and skipped individually while the rest of the
//!   bundle still imports.
//! - Factory Blueprints are never auto-started on import; they are returned to
//!   the caller so the UI can open `SetupFactorySheet` pre-populated for review.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use chrono::Utc;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::bots::{self, Bot, BotPermission};
use crate::db::Database;
use crate::factory::recipe::{
    RecipeTemplate, load_recipe_templates, save_recipe_templates, validate_recipe,
};
use crate::factory::setup::check_index_graph;
use crate::factory::state::clean_optional_role;
use crate::factory::templates::{self, MAX_TEMPLATE_NAME_CHARS, clean_template_name};
use crate::model::{
    DeliveryMode, FactoryPermissions, Recipe, RecipeAgent, RoleKind, TaskRisk, TaskStage,
};
use crate::workflow::Workflow;
use crate::workflow::catalog::{self as workflow_catalog, MAX_WORKFLOW_ID_LEN};
use crate::workflow::format::{Definition as WorkflowDefinition, Step as WorkflowStep};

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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub out_of_scope: String,
    /// Zero-based positions of other tasks in the same blueprint that this task
    /// waits for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<usize>,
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

/// Source-qualified reference to a bot row for export so exporting an
/// overridden built-in or repository row exports that row rather than the
/// override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotExportRef {
    pub handle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<bots::effective::BotSource>,
}

/// Source-qualified reference to a workflow row for export so exporting an
/// overridden built-in or repository row exports that row rather than the
/// override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowExportRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<workflow_catalog::WorkflowSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_path: Option<String>,
}

/// Selection of items to include when exporting a bundle.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExportSelection {
    #[serde(default)]
    pub bot_handles: Vec<String>,
    #[serde(default)]
    pub bots: Vec<BotExportRef>,
    #[serde(default)]
    pub workflow_ids: Vec<String>,
    #[serde(default)]
    pub workflows: Vec<WorkflowExportRef>,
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

/// What an imported bot or workflow name conflicts with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportConflict {
    App,
    Builtin,
    Repository { repository_name: String },
}

/// A command step a workflow definition would execute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowCommandPreview {
    pub step: String,
    pub run: Vec<String>,
    pub needs_approval: bool,
}

/// Whether importing recipe templates from this bundle can change the default
/// recipe used by `recipe_for_new_factory`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DefaultRecipeImpact {
    /// No saved recipe templates exist yet; importing would make this template
    /// the first saved template (and thus the default for new factories).
    BecomesDefault { template_name: String },
    /// Overwriting this template would replace the first saved template, which
    /// is the default for new factories.
    OverwritesDefault { template_name: String },
}

/// Explicit choice when an import would change the default recipe for new
/// factories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultRecipeChoice {
    /// Allow the imported template to become or replace the default recipe.
    UseImported,
    /// Keep the current default recipe (skip recipe templates when the built-in
    /// default is active, or import as a renamed copy when overwriting the first
    /// saved template).
    KeepCurrent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BotImportPreview {
    pub handle: String,
    pub name: String,
    pub permission: BotPermission,
    pub elevated_permission: bool,
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<ImportConflict>,
    pub issues: Vec<String>,
    pub bot: Bot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowImportPreview {
    pub id: String,
    pub step_count: usize,
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<ImportConflict>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<WorkflowCommandPreview>,
    pub issues: Vec<String>,
    pub definition: WorkflowDefinition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecipeTemplateImportPreview {
    pub name: String,
    pub role_count: usize,
    pub has_workflow_lua: bool,
    pub conflict: bool,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_recipe_impact: Option<DefaultRecipeImpact>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BundleImportOptions {
    #[serde(default)]
    pub conflict_resolution: ConflictResolution,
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
    #[serde(default)]
    pub default_recipe_choice: Option<DefaultRecipeChoice>,
}

fn default_true() -> bool {
    true
}

impl Default for BundleImportOptions {
    fn default() -> Self {
        Self {
            conflict_resolution: ConflictResolution::Rename,
            import_bots: true,
            import_workflows: true,
            import_recipe_templates: true,
            import_factories: true,
            selected_bot_handles: None,
            selected_workflow_ids: None,
            selected_recipe_template_names: None,
            selected_factory_names: None,
            default_recipe_choice: None,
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

    // 5. Standalone FactoryBlueprint (`goal` + `recipe`)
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
    let mut bundle = PortableBundle::default();
    let repo_id = selection.repository_id.as_deref();

    let bot_refs: Vec<BotExportRef> = selection
        .bots
        .iter()
        .cloned()
        .chain(selection.bot_handles.iter().map(|handle| BotExportRef {
            handle: handle.clone(),
            source: None,
        }))
        .collect();

    if !bot_refs.is_empty() {
        let list =
            bots::effective::list(db, repo_id).map_err(|e| BundleError::Storage(e.to_string()))?;
        for bot_ref in &bot_refs {
            let wanted = bots::model::handle_key(&bot_ref.handle);
            let listed = match bot_ref.source {
                Some(source) => list
                    .bots
                    .iter()
                    .find(|b| {
                        b.source == source
                            && bots::model::handle_key(&b.entry.handle) == wanted
                            && b.entry.bot.is_some()
                    })
                    .or_else(|| {
                        list.bots.iter().find(|b| {
                            b.source == source && bots::model::handle_key(&b.entry.handle) == wanted
                        })
                    }),
                None => list.find(&bot_ref.handle),
            }
            .ok_or_else(|| BundleError::NotFound(format!("bot {:?} not found", bot_ref.handle)))?;
            let bot = listed.entry.bot.clone().ok_or_else(|| {
                BundleError::Invalid(format!(
                    "bot {:?} is unusable and cannot be exported",
                    bot_ref.handle
                ))
            })?;
            bundle.bots.push(bot);
        }
    }

    let workflow_refs: Vec<WorkflowExportRef> = selection
        .workflows
        .iter()
        .cloned()
        .chain(selection.workflow_ids.iter().map(|id| WorkflowExportRef {
            id: id.clone(),
            source: None,
            origin_path: None,
        }))
        .collect();

    if !workflow_refs.is_empty() {
        let list =
            workflow_catalog::list(db, repo_id).map_err(|e| BundleError::Storage(e.to_string()))?;
        for wf_ref in &workflow_refs {
            let wanted = workflow_catalog::id_key(&wf_ref.id);
            let matches_ref = |w: &&workflow_catalog::ListedWorkflow, source| {
                w.source == source
                    && workflow_catalog::id_key(&w.id) == wanted
                    && (wf_ref.origin_path.is_none() || w.origin_path == wf_ref.origin_path)
            };
            let listed = match wf_ref.source {
                Some(source) => list
                    .workflows
                    .iter()
                    .find(|w| matches_ref(w, source) && w.definition.is_some())
                    .or_else(|| list.workflows.iter().find(|w| matches_ref(w, source))),
                None => list.find(&wf_ref.id),
            }
            .ok_or_else(|| BundleError::NotFound(format!("workflow {:?} not found", wf_ref.id)))?;
            let def = listed.definition.clone().ok_or_else(|| {
                BundleError::Invalid(format!(
                    "workflow {:?} is unusable and cannot be exported",
                    wf_ref.id
                ))
            })?;
            bundle.workflows.push(def);
        }
    }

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
            let all_tasks = db
                .list_factory_tasks(factory_id)
                .map_err(|e| BundleError::Storage(e.to_string()))?;
            let active_tasks: Vec<_> = all_tasks
                .into_iter()
                .filter(|t| t.stage != TaskStage::Done)
                .collect();
            let id_to_index: HashMap<&str, usize> = active_tasks
                .iter()
                .enumerate()
                .map(|(i, t)| (t.id.as_str(), i))
                .collect();
            let blueprint_tasks = active_tasks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let mut seen_deps = HashSet::new();
                    let depends_on: Vec<usize> = t
                        .depends_on
                        .iter()
                        .filter_map(|dep_id| id_to_index.get(dep_id.as_str()).copied())
                        .filter(|&dep_idx| dep_idx != i && seen_deps.insert(dep_idx))
                        .collect();
                    FactoryBlueprintTask {
                        title: t.title.clone(),
                        spec: t.spec.clone(),
                        risk: t.risk,
                        hot_files: t.hot_files.clone(),
                        acceptance: t.acceptance.clone(),
                        out_of_scope: t.out_of_scope.clone(),
                        depends_on,
                        implement_role: t.implement_role.clone(),
                        review_role: t.review_role.clone(),
                    }
                })
                .collect();
            bundle.factories.push(FactoryBlueprint {
                name: factory.name,
                goal: factory.goal,
                delivery_mode: factory.delivery_mode,
                max_workers: factory.max_workers,
                budget_usd: factory.budget_usd,
                permissions: factory.permissions,
                recipe: factory.recipe,
                tasks: blueprint_tasks,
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

/// Built-in and registered-repository bot handles and workflow IDs that an
/// imported app item would collide with (or override).
struct ExternalCatalogNames {
    builtin_bots: HashSet<String>,
    repo_bots: HashMap<String, Vec<String>>,
    builtin_workflows: HashSet<String>,
    repo_workflows: HashMap<String, Vec<String>>,
}

impl ExternalCatalogNames {
    fn load(db: &Database) -> Result<Self, BundleError> {
        let builtin_bots: HashSet<String> = bots::builtin::builtin_bots()
            .into_iter()
            .map(|b| bots::model::handle_key(&b.handle))
            .collect();
        let builtin_workflows: HashSet<String> = workflow_catalog::builtin_workflows()
            .into_iter()
            .map(|w| workflow_catalog::id_key(&w.id))
            .collect();

        let mut repo_bots: HashMap<String, Vec<String>> = HashMap::new();
        let mut repo_workflows: HashMap<String, Vec<String>> = HashMap::new();

        let repos = db
            .list_repositories()
            .map_err(|e| BundleError::Storage(e.to_string()))?;
        for repo in repos {
            let path = Path::new(&repo.path);
            if !path.is_dir() {
                continue;
            }
            if let Ok(Some(cfg)) = crate::config::load_config(path) {
                let mut seen_handles = HashSet::new();
                for entry in cfg.bots.entries {
                    let key = bots::model::handle_key(&entry.handle);
                    if !key.is_empty() && seen_handles.insert(key.clone()) {
                        repo_bots.entry(key).or_default().push(repo.name.clone());
                    }
                }
            }
            let (wf_entries, _problem) = workflow_catalog::load_repo_workflows(path);
            let mut seen_ids = HashSet::new();
            for entry in wf_entries {
                let key = workflow_catalog::id_key(&entry.id);
                if !key.is_empty() && seen_ids.insert(key.clone()) {
                    repo_workflows
                        .entry(key)
                        .or_default()
                        .push(repo.name.clone());
                }
            }
        }

        Ok(Self {
            builtin_bots,
            repo_bots,
            builtin_workflows,
            repo_workflows,
        })
    }

    fn bot_conflicts(&self, app_handles: &HashSet<String>, handle: &str) -> Vec<ImportConflict> {
        let key = bots::model::handle_key(handle);
        let mut out = Vec::new();
        if app_handles.contains(&key) {
            out.push(ImportConflict::App);
        }
        if self.builtin_bots.contains(&key) {
            out.push(ImportConflict::Builtin);
        }
        if let Some(repos) = self.repo_bots.get(&key) {
            for repository_name in repos {
                out.push(ImportConflict::Repository {
                    repository_name: repository_name.clone(),
                });
            }
        }
        out
    }

    fn workflow_conflicts(&self, app_ids: &HashSet<String>, id: &str) -> Vec<ImportConflict> {
        let key = workflow_catalog::id_key(id);
        let mut out = Vec::new();
        if app_ids.contains(&key) {
            out.push(ImportConflict::App);
        }
        if self.builtin_workflows.contains(&key) {
            out.push(ImportConflict::Builtin);
        }
        if let Some(repos) = self.repo_workflows.get(&key) {
            for repository_name in repos {
                out.push(ImportConflict::Repository {
                    repository_name: repository_name.clone(),
                });
            }
        }
        out
    }

    fn all_bot_keys(&self) -> impl Iterator<Item = String> + '_ {
        self.builtin_bots
            .iter()
            .cloned()
            .chain(self.repo_bots.keys().cloned())
    }

    fn all_workflow_keys(&self) -> impl Iterator<Item = String> + '_ {
        self.builtin_workflows
            .iter()
            .cloned()
            .chain(self.repo_workflows.keys().cloned())
    }
}

fn workflow_commands(def: &WorkflowDefinition) -> Vec<WorkflowCommandPreview> {
    def.steps
        .iter()
        .filter_map(|(step_name, step)| match step {
            WorkflowStep::Command(cmd) => Some(WorkflowCommandPreview {
                step: step_name.clone(),
                run: cmd.run.clone(),
                needs_approval: cmd.needs_approval,
            }),
            _ => None,
        })
        .collect()
}

fn validate_blueprint(bp: &FactoryBlueprint) -> Vec<String> {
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
    let graph: Vec<&[usize]> = bp.tasks.iter().map(|t| t.depends_on.as_slice()).collect();
    if let Err(err) = check_index_graph(&graph, |i| bp.tasks[i].title.as_str()) {
        issues.push(err.to_string());
    }
    if !bp.recipe.roles.is_empty() {
        for (i, task) in bp.tasks.iter().enumerate() {
            if let Err(err) = clean_optional_role(
                &bp.recipe,
                task.implement_role.as_deref(),
                RoleKind::Implement,
            ) {
                issues.push(format!("task {} ({:?}): {err}", i + 1, task.title));
            }
            if let Err(err) =
                clean_optional_role(&bp.recipe, task.review_role.as_deref(), RoleKind::Review)
            {
                issues.push(format!("task {} ({:?}): {err}", i + 1, task.title));
            }
        }
    }
    issues
}

/// Validate a bundle JSON string and preview conflicts/warnings without writing
/// anything to the database.
pub fn preview_import(db: &Database, raw_json: &str) -> Result<BundleImportPreview, BundleError> {
    let ParsedBundle { bundle, unreadable } = parse_bundle(raw_json)?;
    let external = ExternalCatalogNames::load(db)?;

    let existing_bot_handles: HashSet<String> = bots::store::load(db)
        .map_err(|e| BundleError::Storage(e.to_string()))?
        .into_iter()
        .map(|entry| bots::model::handle_key(&entry.handle))
        .collect();

    let existing_workflow_ids: HashSet<String> = workflow_catalog::list(db, None)
        .map_err(|e| BundleError::Storage(e.to_string()))?
        .workflows
        .into_iter()
        .filter(|w| w.source == workflow_catalog::WorkflowSource::App)
        .map(|w| workflow_catalog::id_key(&w.id))
        .collect();

    let existing_templates =
        load_recipe_templates(db).map_err(|e| BundleError::Storage(e.to_string()))?;
    let existing_template_names: HashSet<String> = existing_templates
        .iter()
        .map(|t| t.name.trim().to_lowercase())
        .collect();

    let mut has_errors = !unreadable.is_empty();

    let bots_preview: Vec<BotImportPreview> = bundle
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
            let conflicts = external.bot_conflicts(&existing_bot_handles, &bot.handle);
            let conflict = !conflicts.is_empty();
            let elevated = bot.permission.edits_files();
            BotImportPreview {
                handle: bot.handle.clone(),
                name: bot.name.clone(),
                permission: bot.permission,
                elevated_permission: elevated,
                conflict,
                conflicts,
                issues,
                bot,
            }
        })
        .collect();

    let workflows_preview: Vec<WorkflowImportPreview> = bundle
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
            let conflicts = external.workflow_conflicts(&existing_workflow_ids, &def.id);
            let conflict = !conflicts.is_empty();
            let commands = workflow_commands(&def);
            WorkflowImportPreview {
                id: def.id.clone(),
                step_count: def.steps.len(),
                conflict,
                conflicts,
                commands,
                issues,
                definition: def,
            }
        })
        .collect();

    let templates_preview: Vec<RecipeTemplateImportPreview> = bundle
        .recipe_templates
        .into_iter()
        .map(|tpl| {
            let mut issues = Vec::new();
            if let Err(err) = clean_template_name(&tpl.name) {
                issues.push(err.to_string());
            }
            for issue in validate_recipe(&tpl.recipe) {
                if !issue.is_warning() {
                    issues.push(issue.to_string());
                }
            }
            if !issues.is_empty() {
                has_errors = true;
            }
            let conflict = existing_template_names.contains(&tpl.name.trim().to_lowercase());
            let has_workflow_lua = tpl
                .recipe
                .workflow_lua
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            RecipeTemplateImportPreview {
                name: tpl.name.clone(),
                role_count: tpl.recipe.roles.len(),
                has_workflow_lua,
                conflict,
                issues,
                template: tpl,
            }
        })
        .collect();

    let default_recipe_impact = if existing_templates.is_empty() {
        templates_preview
            .iter()
            .find(|tpl| tpl.issues.is_empty())
            .map(|tpl| DefaultRecipeImpact::BecomesDefault {
                template_name: tpl.name.trim().to_string(),
            })
    } else {
        let first = &existing_templates[0];
        let first_key = first.name.trim().to_lowercase();
        templates_preview
            .iter()
            .any(|tpl| tpl.issues.is_empty() && tpl.name.trim().to_lowercase() == first_key)
            .then(|| DefaultRecipeImpact::OverwritesDefault {
                template_name: first.name.clone(),
            })
    };

    let factories_preview: Vec<FactoryBlueprintImportPreview> = bundle
        .factories
        .into_iter()
        .map(|bp| {
            let issues = validate_blueprint(&bp);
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
        default_recipe_impact,
    })
}

fn clamp_id_with_suffix(base: &str, suffix: &str, max_chars: usize) -> String {
    let suffix_len = suffix.chars().count();
    let max_base = max_chars.saturating_sub(suffix_len);
    let prefix: String = base.chars().take(max_base).collect();
    let trimmed = prefix.trim_end_matches('-');
    let stem = if trimmed.is_empty() {
        prefix.chars().take(1).collect::<String>()
    } else {
        trimmed.to_string()
    };
    format!("{stem}{suffix}")
}

fn clamp_template_name_with_suffix(base: &str, suffix: &str, max_chars: usize) -> String {
    let suffix_len = suffix.chars().count();
    let max_base = max_chars.saturating_sub(suffix_len);
    let prefix: String = base.chars().take(max_base).collect();
    let trimmed = prefix.trim_end();
    let stem = if trimmed.is_empty() {
        prefix.chars().take(1).collect::<String>()
    } else {
        trimmed.to_string()
    };
    format!("{stem}{suffix}")
}

fn unique_handle(base: &str, taken: &HashSet<String>) -> String {
    let base_trimmed = base.trim();
    let candidate = clamp_id_with_suffix(base_trimmed, "-imported", bots::model::MAX_HANDLE_CHARS);
    if !taken.contains(&bots::model::handle_key(&candidate)) {
        return candidate;
    }
    for n in 2..=999 {
        let suffix = format!("-imported-{n}");
        let candidate = clamp_id_with_suffix(base_trimmed, &suffix, bots::model::MAX_HANDLE_CHARS);
        if !taken.contains(&bots::model::handle_key(&candidate)) {
            return candidate;
        }
    }
    let suffix = format!("-imported-{}", Utc::now().timestamp());
    clamp_id_with_suffix(base_trimmed, &suffix, bots::model::MAX_HANDLE_CHARS)
}

fn unique_workflow_id(base: &str, taken: &HashSet<String>) -> String {
    let base_trimmed = base.trim();
    let candidate = clamp_id_with_suffix(base_trimmed, "-imported", MAX_WORKFLOW_ID_LEN);
    if !taken.contains(&workflow_catalog::id_key(&candidate)) {
        return candidate;
    }
    for n in 2..=999 {
        let suffix = format!("-imported-{n}");
        let candidate = clamp_id_with_suffix(base_trimmed, &suffix, MAX_WORKFLOW_ID_LEN);
        if !taken.contains(&workflow_catalog::id_key(&candidate)) {
            return candidate;
        }
    }
    let suffix = format!("-imported-{}", Utc::now().timestamp());
    clamp_id_with_suffix(base_trimmed, &suffix, MAX_WORKFLOW_ID_LEN)
}

fn unique_template_name(base: &str, taken: &HashSet<String>) -> String {
    let base_trimmed = base.trim();
    let candidate =
        clamp_template_name_with_suffix(base_trimmed, " (imported)", MAX_TEMPLATE_NAME_CHARS);
    if !taken.contains(&candidate.to_lowercase()) {
        return candidate;
    }
    for n in 2..=999 {
        let suffix = format!(" (imported {n})");
        let candidate =
            clamp_template_name_with_suffix(base_trimmed, &suffix, MAX_TEMPLATE_NAME_CHARS);
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    let suffix = format!(" (imported {})", Utc::now().timestamp());
    clamp_template_name_with_suffix(base_trimmed, &suffix, MAX_TEMPLATE_NAME_CHARS)
}

/// Apply an import bundle atomically using the caller's options and conflict
/// resolution. All writes (bots, workflows, recipe templates) execute under
/// the templates lock and within a single SQLite write transaction so a failure
/// partway saves nothing. Factory Blueprints are validated and returned for
/// interactive setup rather than auto-started.
pub fn apply_import(
    db: &Database,
    raw_json: &str,
    options: &BundleImportOptions,
    lacks_commands: &dyn Fn(&RecipeAgent) -> bool,
) -> Result<BundleImportResult, BundleError> {
    let ParsedBundle { bundle, unreadable } = parse_bundle(raw_json)?;
    if bundle.bots.is_empty()
        && bundle.workflows.is_empty()
        && bundle.recipe_templates.is_empty()
        && bundle.factories.is_empty()
        && unreadable.is_empty()
    {
        return Err(BundleError::Empty);
    }

    // Read external repo configs/workflows before taking write locks.
    let external = ExternalCatalogNames::load(db)?;

    // Acquire TEMPLATES_LOCK before SQLite's write lock to keep lock ordering
    // consistent with `factory::templates::{save_template, delete_template}`.
    let _templates_guard = templates::lock_templates();
    let tx = db
        .immediate_tx()
        .map_err(|e| BundleError::Storage(e.to_string()))?;

    let mut result = BundleImportResult::default();

    for item in &unreadable {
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

    // 1. Prepare and stage bot writes
    let mut bots_to_save = None;
    if options.import_bots && !bundle.bots.is_empty() {
        let mut bot_raws =
            bots::store::load_raw(db).map_err(|e| BundleError::Storage(e.to_string()))?;
        let mut taken_handles: HashSet<String> = bots::entry::parse_all(&bot_raws)
            .into_iter()
            .map(|e| bots::model::handle_key(&e.handle))
            .chain(external.all_bot_keys())
            .collect();
        let mut changed = false;

        for mut bot in bundle.bots {
            if let Some(ref filter) = options.selected_bot_handles
                && !filter
                    .iter()
                    .any(|h| bots::model::handle_key(h) == bots::model::handle_key(&bot.handle))
            {
                continue;
            }
            let issues: Vec<String> = bots::model::validate(&bot)
                .into_iter()
                .map(|i| i.to_string())
                .collect();
            if !issues.is_empty() {
                result.skipped_bots.push(bot.handle.clone());
                result.warnings.push(format!(
                    "Skipped invalid bot {:?}: {}",
                    bot.handle,
                    issues.join("; ")
                ));
                continue;
            }

            let key = bots::model::handle_key(&bot.handle);
            let exists = taken_handles.contains(&key);
            if exists {
                match options.conflict_resolution {
                    ConflictResolution::Skip => {
                        result.skipped_bots.push(bot.handle);
                        continue;
                    }
                    ConflictResolution::Overwrite => {
                        let raw = bots::store::checked(&bot)
                            .map_err(|e| BundleError::Invalid(e.to_string()))?;
                        if let Some(at) = bots::store::position(&bot_raws, &bot.handle) {
                            bot_raws[at] = raw;
                        } else {
                            // Overriding a built-in or repository bot creates an
                            // app bot with the same handle.
                            bot_raws.push(raw);
                        }
                        for warning in bots::model::check_command_native(&bot, lacks_commands) {
                            result
                                .warnings
                                .push(format!("Bot {:?}: {warning}", bot.handle));
                        }
                        taken_handles.insert(key);
                        result.imported_bots.push(bot.handle);
                        changed = true;
                        continue;
                    }
                    ConflictResolution::Rename => {
                        bot.handle = unique_handle(&bot.handle, &taken_handles);
                    }
                }
            }

            let raw =
                bots::store::checked(&bot).map_err(|e| BundleError::Invalid(e.to_string()))?;
            for warning in bots::model::check_command_native(&bot, lacks_commands) {
                result
                    .warnings
                    .push(format!("Bot {:?}: {warning}", bot.handle));
            }
            let handle = bot.handle.clone();
            bot_raws.push(raw);
            taken_handles.insert(bots::model::handle_key(&handle));
            result.imported_bots.push(handle);
            changed = true;
        }

        if changed {
            bots_to_save = Some(bot_raws);
        }
    }

    // 2. Prepare and stage workflow writes
    let mut workflows_to_save = None;
    if options.import_workflows && !bundle.workflows.is_empty() {
        let mut wf_raws =
            workflow_catalog::load_raw(db).map_err(|e| BundleError::Storage(e.to_string()))?;
        let mut taken_ids: HashSet<String> = wf_raws
            .iter()
            .filter_map(|raw| {
                let value: Value = serde_json::from_str(raw.get()).ok()?;
                value
                    .get("id")
                    .and_then(Value::as_str)
                    .map(workflow_catalog::id_key)
            })
            .chain(external.all_workflow_keys())
            .collect();
        let mut changed = false;

        for mut def in bundle.workflows {
            if let Some(ref filter) = options.selected_workflow_ids
                && !filter
                    .iter()
                    .any(|id| workflow_catalog::id_key(id) == workflow_catalog::id_key(&def.id))
            {
                continue;
            }
            let issues: Vec<String> = workflow_catalog::validate_definition(&def)
                .into_iter()
                .map(|e| e.to_string())
                .collect();
            if !issues.is_empty() {
                result.skipped_workflows.push(def.id.clone());
                result.warnings.push(format!(
                    "Skipped invalid workflow {:?}: {}",
                    def.id,
                    issues.join("; ")
                ));
                continue;
            }

            let key = workflow_catalog::id_key(&def.id);
            let exists = taken_ids.contains(&key);
            if exists {
                match options.conflict_resolution {
                    ConflictResolution::Skip => {
                        result.skipped_workflows.push(def.id);
                        continue;
                    }
                    ConflictResolution::Overwrite => {
                        let raw = workflow_catalog::checked(&def)
                            .map_err(|e| BundleError::Invalid(e.to_string()))?;
                        if let Some(at) = workflow_catalog::position(&wf_raws, &def.id) {
                            wf_raws[at] = raw;
                        } else {
                            // Overriding a built-in or repository workflow creates
                            // an app workflow with the same id.
                            wf_raws.push(raw);
                        }
                        taken_ids.insert(key);
                        result.imported_workflows.push(def.id);
                        changed = true;
                        continue;
                    }
                    ConflictResolution::Rename => {
                        def.id = unique_workflow_id(&def.id, &taken_ids);
                    }
                }
            }

            let raw =
                workflow_catalog::checked(&def).map_err(|e| BundleError::Invalid(e.to_string()))?;
            let id = def.id.clone();
            wf_raws.push(raw);
            taken_ids.insert(workflow_catalog::id_key(&id));
            result.imported_workflows.push(id);
            changed = true;
        }

        if changed {
            workflows_to_save = Some(wf_raws);
        }
    }

    // 3. Prepare and stage recipe template writes
    let mut templates_to_save = None;
    if options.import_recipe_templates && !bundle.recipe_templates.is_empty() {
        let mut templates =
            load_recipe_templates(db).map_err(|e| BundleError::Storage(e.to_string()))?;
        let had_templates_initially = !templates.is_empty();
        let initial_default_key = templates.first().map(|t| t.name.trim().to_lowercase());
        let mut taken_names: HashSet<String> = templates
            .iter()
            .map(|t| t.name.trim().to_lowercase())
            .collect();

        let mut valid_templates = Vec::new();
        for tpl in bundle.recipe_templates {
            if let Some(ref filter) = options.selected_recipe_template_names
                && !filter
                    .iter()
                    .any(|n| n.trim().eq_ignore_ascii_case(tpl.name.trim()))
            {
                continue;
            }
            let mut issues = Vec::new();
            let cleaned_name = match clean_template_name(&tpl.name) {
                Ok(n) => Some(n),
                Err(err) => {
                    issues.push(err.to_string());
                    None
                }
            };
            for issue in validate_recipe(&tpl.recipe) {
                if !issue.is_warning() {
                    issues.push(issue.to_string());
                }
            }
            if !issues.is_empty() {
                result.skipped_recipe_templates.push(tpl.name.clone());
                result.warnings.push(format!(
                    "Skipped invalid recipe template {:?}: {}",
                    tpl.name,
                    issues.join("; ")
                ));
                continue;
            }
            valid_templates.push(RecipeTemplate {
                name: cleaned_name.unwrap_or_else(|| tpl.name.trim().to_string()),
                recipe: tpl.recipe,
            });
        }

        if !valid_templates.is_empty() {
            // Protect against silently changing the default recipe for new factories.
            let mut skip_all_templates = false;
            let mut preserve_first_template = false;

            if !had_templates_initially {
                match options.default_recipe_choice {
                    Some(DefaultRecipeChoice::UseImported) => {}
                    Some(DefaultRecipeChoice::KeepCurrent) => {
                        skip_all_templates = true;
                    }
                    None => {
                        return Err(BundleError::Invalid(
                            "importing a recipe template would change the default recipe for new \
                             factories; choose whether to make it the default or keep the built-in \
                             default"
                                .into(),
                        ));
                    }
                }
            } else if options.conflict_resolution == ConflictResolution::Overwrite
                && let Some(ref first_key) = initial_default_key
                && valid_templates
                    .iter()
                    .any(|t| t.name.to_lowercase() == *first_key)
            {
                match options.default_recipe_choice {
                    Some(DefaultRecipeChoice::UseImported) => {}
                    Some(DefaultRecipeChoice::KeepCurrent) => {
                        preserve_first_template = true;
                    }
                    None => {
                        return Err(BundleError::Invalid(
                            "overwriting the first saved recipe template would change the default \
                             recipe for new factories; choose whether to replace it or keep the \
                             current default"
                                .into(),
                        ));
                    }
                }
            }

            if skip_all_templates {
                for tpl in valid_templates {
                    result.skipped_recipe_templates.push(tpl.name);
                }
            } else {
                let mut changed = false;
                for mut tpl in valid_templates {
                    let key = tpl.name.to_lowercase();
                    let exists = taken_names.contains(&key);
                    if exists {
                        match options.conflict_resolution {
                            ConflictResolution::Skip => {
                                result.skipped_recipe_templates.push(tpl.name);
                                continue;
                            }
                            ConflictResolution::Overwrite => {
                                if preserve_first_template
                                    && initial_default_key.as_deref() == Some(key.as_str())
                                {
                                    tpl.name = unique_template_name(&tpl.name, &taken_names);
                                } else {
                                    clean_template_name(&tpl.name)
                                        .map_err(|e| BundleError::Invalid(e.to_string()))?;
                                    if let Some(slot) = templates.iter_mut().find(|existing| {
                                        existing.name.trim().eq_ignore_ascii_case(&tpl.name)
                                    }) {
                                        *slot = tpl.clone();
                                    } else {
                                        templates.push(tpl.clone());
                                    }
                                    result.imported_recipe_templates.push(tpl.name);
                                    changed = true;
                                    continue;
                                }
                            }
                            ConflictResolution::Rename => {
                                tpl.name = unique_template_name(&tpl.name, &taken_names);
                            }
                        }
                    }
                    tpl.name = clean_template_name(&tpl.name)
                        .map_err(|e| BundleError::Invalid(e.to_string()))?;
                    taken_names.insert(tpl.name.to_lowercase());
                    result.imported_recipe_templates.push(tpl.name.clone());
                    templates.push(tpl);
                    changed = true;
                }

                if changed {
                    templates_to_save = Some(templates);
                }
            }
        }
    }

    // 4. Validate and return factory blueprints for interactive setup (never auto-started)
    if options.import_factories {
        for bp in bundle.factories {
            if let Some(ref filter) = options.selected_factory_names
                && !filter.iter().any(|n| n == &bp.name)
            {
                continue;
            }
            let issues = validate_blueprint(&bp);
            if !issues.is_empty() {
                result.warnings.push(format!(
                    "Skipped invalid factory blueprint {:?}: {}",
                    bp.name,
                    issues.join("; ")
                ));
                continue;
            }
            result.factory_blueprints.push(bp);
        }
    }

    // 5. Commit all writes together in one transaction.
    if let Some(ref raws) = bots_to_save {
        bots::store::save_raw(db, raws).map_err(|e| BundleError::Storage(e.to_string()))?;
    }
    if let Some(ref raws) = workflows_to_save {
        workflow_catalog::save_raw(db, raws).map_err(|e| BundleError::Storage(e.to_string()))?;
    }
    if let Some(ref templates) = templates_to_save {
        save_recipe_templates(db, templates).map_err(|e| BundleError::Storage(e.to_string()))?;
    }

    tx.commit()
        .map_err(|e| BundleError::Storage(e.to_string()))?;

    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use super::*;
    use crate::bots::effective::BotSource;
    use crate::factory::recipe::{RECIPE_TEMPLATES_SETTING_KEY, default_recipe};
    use crate::model::{PromptSource, Repository, Workspace};
    use crate::workflow::catalog::{APP_WORKFLOWS_SETTING_KEY, REPO_WORKFLOWS_DIR, WorkflowSource};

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

    fn sample_repo(id: &str, path: &Path, name: &str) -> Repository {
        Repository {
            id: id.into(),
            path: path.to_string_lossy().into_owned(),
            name: name.into(),
            path_slug: name.into(),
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
        }
    }

    fn insert_factory_with_tasks(
        db: &Database,
        factory_id: &str,
        recipe: &Recipe,
        tasks: Vec<crate::model::FactoryTask>,
    ) {
        let repo = sample_repo("repo-1", Path::new("/tmp/app"), "app");
        let _ = db.insert_repository(&repo);
        let ws = Workspace {
            id: format!("ws-lead-{factory_id}"),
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
            id: factory_id.into(),
            repository_id: repo.id,
            lead_workspace_id: ws.id,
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
        for task in tasks {
            db.insert_factory_task(&task).unwrap();
        }
    }

    fn make_task(
        id: &str,
        factory_id: &str,
        title: &str,
        stage: TaskStage,
        sort_order: i64,
    ) -> crate::model::FactoryTask {
        crate::model::FactoryTask {
            id: id.into(),
            factory_id: factory_id.into(),
            title: title.into(),
            spec: "Check edge cases".into(),
            acceptance: vec!["All tests pass".into()],
            out_of_scope: String::new(),
            stage,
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
            sort_order,
            created_at: "2026-12-29T00:00:00Z".into(),
            updated_at: "2026-12-29T00:00:00Z".into(),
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

        let task = make_task(
            "t-1",
            "f-live-1",
            "Audit token parsing",
            TaskStage::Backlog,
            0,
        );
        insert_factory_with_tasks(&db, "f-live-1", &recipe, vec![task]);

        let exported = export_bundle(
            &db,
            &ExportSelection {
                bot_handles: vec!["sec-bot".into()],
                workflow_ids: vec!["team-pr-flow".into()],
                recipe_template_names: vec!["Strict Rust".into()],
                factory_ids: vec!["f-live-1".into()],
                inline_recipe: None,
                repository_id: None,
                ..ExportSelection::default()
            },
        )
        .unwrap();

        let json = serde_json::to_string_pretty(&exported).unwrap();
        // Ensure machine-local IDs are never leaked in the exported JSON.
        assert!(!json.contains("sess-secret"));
        assert!(!json.contains("ws-lead-f-live-1"));
        assert!(!json.contains("f-live-1"));

        // Import into a fresh database.
        let target_db = Database::open_in_memory().unwrap();
        let preview = preview_import(&target_db, &json).unwrap();
        assert!(!preview.has_errors);
        assert_eq!(preview.total_items, 4);
        assert_eq!(preview.bots.len(), 1);
        assert_eq!(preview.workflows.len(), 1);
        assert_eq!(preview.workflows[0].commands.len(), 1);
        assert_eq!(preview.workflows[0].commands[0].step, "checks");
        assert_eq!(preview.workflows[0].commands[0].run, vec!["make", "check"]);
        assert!(!preview.workflows[0].commands[0].needs_approval);
        assert_eq!(preview.recipe_templates.len(), 1);
        assert!(preview.recipe_templates[0].has_workflow_lua);
        assert_eq!(
            preview.default_recipe_impact,
            Some(DefaultRecipeImpact::BecomesDefault {
                template_name: "Strict Rust".into(),
            })
        );
        assert_eq!(preview.factories.len(), 1);
        assert_eq!(preview.factories[0].task_count, 1);
        assert_eq!(
            preview.factories[0].elevated_permissions,
            vec!["push_branches", "open_prs"]
        );

        let applied = apply_import(
            &target_db,
            &json,
            &BundleImportOptions {
                default_recipe_choice: Some(DefaultRecipeChoice::UseImported),
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(applied.imported_bots, vec!["sec-bot"]);
        assert_eq!(applied.imported_workflows, vec!["team-pr-flow"]);
        assert_eq!(applied.imported_recipe_templates, vec!["Strict Rust"]);
        assert_eq!(applied.factory_blueprints.len(), 1);

        // Re-importing with Rename creates distinct copies without touching default recipe.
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
    fn blueprints_preserve_dependencies_out_of_scope_role_pins_and_exclude_done_tasks() {
        let db = Database::open_in_memory().unwrap();
        let recipe = default_recipe();

        let done = make_task("t-done", "f-1", "Already shipped", TaskStage::Done, 0);
        let mut first = make_task("t-a", "f-1", "Design schema", TaskStage::Backlog, 1);
        first.depends_on = vec!["t-done".into()];
        first.out_of_scope = "Do not touch UI".into();
        first.implement_role = Some("implement-risky".into());
        first.review_role = Some("review".into());

        let mut second = make_task("t-b", "f-1", "Build API", TaskStage::InFlight, 2);
        second.depends_on = vec!["t-done".into(), "t-a".into()];
        second.out_of_scope = "No mobile".into();

        insert_factory_with_tasks(&db, "f-1", &recipe, vec![done, first, second]);

        let exported = export_bundle(
            &db,
            &ExportSelection {
                factory_ids: vec!["f-1".into()],
                ..ExportSelection::default()
            },
        )
        .unwrap();
        assert_eq!(exported.factories.len(), 1);
        let bp = &exported.factories[0];
        assert_eq!(bp.tasks.len(), 2, "done task must be excluded");
        assert_eq!(bp.tasks[0].title, "Design schema");
        assert!(bp.tasks[0].depends_on.is_empty(), "done dependency dropped");
        assert_eq!(bp.tasks[0].out_of_scope, "Do not touch UI");
        assert_eq!(
            bp.tasks[0].implement_role.as_deref(),
            Some("implement-risky")
        );
        assert_eq!(bp.tasks[0].review_role.as_deref(), Some("review"));

        assert_eq!(bp.tasks[1].title, "Build API");
        assert_eq!(bp.tasks[1].depends_on, vec![0], "remapped past done task");
        assert_eq!(bp.tasks[1].out_of_scope, "No mobile");

        // Round-trip through JSON and preview/apply.
        let json = serde_json::to_string(&exported).unwrap();
        let preview = preview_import(&db, &json).unwrap();
        assert!(!preview.has_errors, "{:?}", preview.factories[0].issues);
        let applied =
            apply_import(&db, &json, &BundleImportOptions::default(), &|_| false).unwrap();
        assert_eq!(applied.factory_blueprints[0], *bp);
    }

    #[test]
    fn older_blueprint_bundles_without_plan_fields_still_import() {
        let db = Database::open_in_memory().unwrap();
        let recipe = default_recipe();
        let legacy_json = serde_json::json!({
            "schema": BUNDLE_SCHEMA,
            "version": BUNDLE_VERSION,
            "factories": [{
                "name": "Legacy",
                "goal": "Old format",
                "recipe": recipe,
                "tasks": [{
                    "title": "Only title"
                }]
            }]
        })
        .to_string();

        let preview = preview_import(&db, &legacy_json).unwrap();
        assert!(!preview.has_errors, "{:?}", preview.factories[0].issues);
        assert_eq!(preview.factories[0].blueprint.tasks[0].out_of_scope, "");
        assert!(
            preview.factories[0].blueprint.tasks[0]
                .depends_on
                .is_empty()
        );
        assert_eq!(preview.factories[0].blueprint.tasks[0].implement_role, None);
        assert_eq!(preview.factories[0].blueprint.tasks[0].review_role, None);
    }

    #[test]
    fn blueprint_validation_catches_invalid_dependency_cycles_and_unknown_role_pins() {
        let db = Database::open_in_memory().unwrap();
        let recipe = default_recipe();
        let bad_bundle = PortableBundle {
            factories: vec![FactoryBlueprint {
                name: "Bad Plan".into(),
                goal: "Cycle and bad role".into(),
                delivery_mode: DeliveryMode::PerTaskPr,
                max_workers: 2,
                budget_usd: None,
                permissions: FactoryPermissions::default(),
                recipe,
                tasks: vec![
                    FactoryBlueprintTask {
                        title: "A".into(),
                        spec: String::new(),
                        risk: TaskRisk::Routine,
                        hot_files: Vec::new(),
                        acceptance: Vec::new(),
                        out_of_scope: String::new(),
                        depends_on: vec![1],
                        implement_role: Some("does-not-exist".into()),
                        review_role: None,
                    },
                    FactoryBlueprintTask {
                        title: "B".into(),
                        spec: String::new(),
                        risk: TaskRisk::Routine,
                        hot_files: Vec::new(),
                        acceptance: Vec::new(),
                        out_of_scope: String::new(),
                        depends_on: vec![0],
                        implement_role: None,
                        review_role: None,
                    },
                ],
            }],
            ..PortableBundle::default()
        };
        let raw = serde_json::to_string(&bad_bundle).unwrap();
        let preview = preview_import(&db, &raw).unwrap();
        assert!(preview.has_errors);
        assert!(
            preview.factories[0]
                .issues
                .iter()
                .any(|m| m.contains("cycle")),
            "{:?}",
            preview.factories[0].issues
        );
        assert!(
            preview.factories[0]
                .issues
                .iter()
                .any(|m| m.contains("does-not-exist")),
            "{:?}",
            preview.factories[0].issues
        );
    }

    #[test]
    fn builtin_and_repository_bot_and_workflow_conflicts_follow_skip_rename_and_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(".claudette.json"),
            serde_json::json!({
                "bots": [{
                    "handle": "repo-guard",
                    "name": "Repo Guard",
                    "instructions": { "inline": "Check repo rules." }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let wf_dir = dir.path().join(REPO_WORKFLOWS_DIR);
        fs::create_dir_all(&wf_dir).unwrap();
        let mut repo_wf = workflow_catalog::builtin_workflows().remove(2);
        repo_wf.id = "repo-flow".into();
        fs::write(
            wf_dir.join("repo-flow.json"),
            serde_json::to_string(&repo_wf).unwrap(),
        )
        .unwrap();

        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&sample_repo("r1", dir.path(), "my-repo"))
            .unwrap();

        let mut builtin_wf = workflow_catalog::builtin_workflows().remove(0);
        builtin_wf.id = "plan-to-pr".into();

        let bundle = PortableBundle {
            bots: vec![
                sample_bot("reviewer", BotPermission::Review),
                sample_bot("repo-guard", BotPermission::Review),
            ],
            workflows: vec![builtin_wf, repo_wf],
            ..PortableBundle::default()
        };
        let raw = serde_json::to_string(&bundle).unwrap();

        let preview = preview_import(&db, &raw).unwrap();
        assert!(preview.bots[0].conflict);
        assert_eq!(preview.bots[0].conflicts, vec![ImportConflict::Builtin]);
        assert!(preview.bots[1].conflict);
        assert_eq!(
            preview.bots[1].conflicts,
            vec![ImportConflict::Repository {
                repository_name: "my-repo".into(),
            }]
        );
        assert!(preview.workflows[0].conflict);
        assert_eq!(
            preview.workflows[0].conflicts,
            vec![ImportConflict::Builtin]
        );
        assert!(preview.workflows[1].conflict);
        assert_eq!(
            preview.workflows[1].conflicts,
            vec![ImportConflict::Repository {
                repository_name: "my-repo".into(),
            }]
        );

        let no_lack = |_: &RecipeAgent| false;

        // Skip leaves app bots and app workflows untouched.
        let skipped = apply_import(
            &db,
            &raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Skip,
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert!(skipped.imported_bots.is_empty());
        assert_eq!(skipped.skipped_bots, vec!["reviewer", "repo-guard"]);
        assert!(skipped.imported_workflows.is_empty());
        assert_eq!(skipped.skipped_workflows, vec!["plan-to-pr", "repo-flow"]);
        assert!(bots::store::load(&db).unwrap().is_empty());

        // Rename creates suffixed copies instead of replacing built-in / repo items.
        let renamed = apply_import(
            &db,
            &raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Rename,
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(
            renamed.imported_bots,
            vec!["reviewer-imported", "repo-guard-imported"]
        );
        assert_eq!(
            renamed.imported_workflows,
            vec!["plan-to-pr-imported", "repo-flow-imported"]
        );

        // Overwrite creates app entries overriding built-in / repo items.
        let overwritten = apply_import(
            &db,
            &raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Overwrite,
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(overwritten.imported_bots, vec!["reviewer", "repo-guard"]);
        assert_eq!(
            overwritten.imported_workflows,
            vec!["plan-to-pr", "repo-flow"]
        );
    }

    #[test]
    fn default_recipe_is_never_changed_silently() {
        let db = Database::open_in_memory().unwrap();
        let no_lack = |_: &RecipeAgent| false;

        let mut custom_recipe = default_recipe();
        custom_recipe.guidance = "Imported default".into();
        let bundle = PortableBundle {
            bots: vec![sample_bot("helper", BotPermission::Review)],
            recipe_templates: vec![RecipeTemplate {
                name: "Team Default".into(),
                recipe: custom_recipe.clone(),
            }],
            ..PortableBundle::default()
        };
        let raw = serde_json::to_string(&bundle).unwrap();

        // Preview flags BecomesDefault when no templates exist.
        let preview = preview_import(&db, &raw).unwrap();
        assert_eq!(
            preview.default_recipe_impact,
            Some(DefaultRecipeImpact::BecomesDefault {
                template_name: "Team Default".into(),
            })
        );

        // Without an explicit choice, import is refused and saves NOTHING (including bots).
        let err = apply_import(&db, &raw, &BundleImportOptions::default(), &no_lack).unwrap_err();
        assert_eq!(err.code(), "bundle_invalid");
        assert!(bots::store::load(&db).unwrap().is_empty());
        assert!(load_recipe_templates(&db).unwrap().is_empty());

        // Choosing KeepCurrent keeps built-in default (skips template) while importing bot.
        let kept = apply_import(
            &db,
            &raw,
            &BundleImportOptions {
                default_recipe_choice: Some(DefaultRecipeChoice::KeepCurrent),
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(kept.imported_bots, vec!["helper"]);
        assert!(kept.imported_recipe_templates.is_empty());
        assert_eq!(kept.skipped_recipe_templates, vec!["Team Default"]);
        assert!(load_recipe_templates(&db).unwrap().is_empty());

        // Choosing UseImported saves the template as the first (default) template.
        let used = apply_import(
            &db,
            &raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Skip,
                default_recipe_choice: Some(DefaultRecipeChoice::UseImported),
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(used.imported_recipe_templates, vec!["Team Default"]);
        assert_eq!(load_recipe_templates(&db).unwrap().len(), 1);

        // Now overwriting the first saved template requires explicit confirmation too.
        let mut updated_recipe = default_recipe();
        updated_recipe.guidance = "Replacement guidance".into();
        let overwrite_raw = serde_json::to_string(&PortableBundle {
            recipe_templates: vec![RecipeTemplate {
                name: "Team Default".into(),
                recipe: updated_recipe.clone(),
            }],
            ..PortableBundle::default()
        })
        .unwrap();

        let preview2 = preview_import(&db, &overwrite_raw).unwrap();
        assert_eq!(
            preview2.default_recipe_impact,
            Some(DefaultRecipeImpact::OverwritesDefault {
                template_name: "Team Default".into(),
            })
        );

        let err2 = apply_import(
            &db,
            &overwrite_raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Overwrite,
                default_recipe_choice: None,
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap_err();
        assert_eq!(err2.code(), "bundle_invalid");
        assert_eq!(
            load_recipe_templates(&db).unwrap()[0].recipe.guidance,
            "Imported default"
        );

        // KeepCurrent on Overwrite preserves templates[0] and imports a renamed copy.
        let copy = apply_import(
            &db,
            &overwrite_raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Overwrite,
                default_recipe_choice: Some(DefaultRecipeChoice::KeepCurrent),
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(
            copy.imported_recipe_templates,
            vec!["Team Default (imported)"]
        );
        let saved = load_recipe_templates(&db).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].recipe.guidance, "Imported default");
        assert_eq!(saved[1].recipe.guidance, "Replacement guidance");

        // UseImported on Overwrite replaces templates[0].
        let replaced = apply_import(
            &db,
            &overwrite_raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Overwrite,
                default_recipe_choice: Some(DefaultRecipeChoice::UseImported),
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(replaced.imported_recipe_templates, vec!["Team Default"]);
        assert_eq!(
            load_recipe_templates(&db).unwrap()[0].recipe.guidance,
            "Replacement guidance"
        );
    }

    #[test]
    fn import_is_all_or_nothing_on_partway_failure() {
        let db = Database::open_in_memory().unwrap();
        // Corrupt the workflows setting so step 2 fails after step 1 (bots) would have run.
        db.set_app_setting(APP_WORKFLOWS_SETTING_KEY, "{not json")
            .unwrap();

        let mut wf = workflow_catalog::builtin_workflows().remove(2);
        wf.id = "custom-flow".into();
        let raw = serde_json::to_string(&PortableBundle {
            bots: vec![sample_bot("atomic-bot", BotPermission::Review)],
            workflows: vec![wf],
            ..PortableBundle::default()
        })
        .unwrap();

        let err = apply_import(&db, &raw, &BundleImportOptions::default(), &|_| false).unwrap_err();
        assert_eq!(err.code(), "config_invalid");
        assert!(
            bots::store::load(&db).unwrap().is_empty(),
            "bot must not be saved when workflow import fails"
        );

        // Also verify failure in templates rolls back both bots and workflows.
        db.delete_app_setting(APP_WORKFLOWS_SETTING_KEY).unwrap();
        db.set_app_setting(RECIPE_TEMPLATES_SETTING_KEY, "{not json")
            .unwrap();
        let mut wf2 = workflow_catalog::builtin_workflows().remove(2);
        wf2.id = "custom-flow-2".into();
        let raw2 = serde_json::to_string(&PortableBundle {
            bots: vec![sample_bot("atomic-bot-2", BotPermission::Review)],
            workflows: vec![wf2],
            recipe_templates: vec![RecipeTemplate {
                name: "Any".into(),
                recipe: default_recipe(),
            }],
            ..PortableBundle::default()
        })
        .unwrap();
        let err2 = apply_import(
            &db,
            &raw2,
            &BundleImportOptions {
                default_recipe_choice: Some(DefaultRecipeChoice::UseImported),
                ..BundleImportOptions::default()
            },
            &|_| false,
        )
        .unwrap_err();
        assert_eq!(err2.code(), "config_invalid");
        assert!(bots::store::load(&db).unwrap().is_empty());
        assert!(workflow_catalog::load_raw(&db).unwrap().is_empty());
    }

    #[test]
    fn renaming_max_length_handles_workflow_ids_and_template_names_stays_within_limits() {
        let db = Database::open_in_memory().unwrap();
        let no_lack = |_: &RecipeAgent| false;

        let long_handle = "b".repeat(bots::model::MAX_HANDLE_CHARS);
        let long_wf_id = "w".repeat(MAX_WORKFLOW_ID_LEN);
        let long_tpl_name = "é".repeat(MAX_TEMPLATE_NAME_CHARS);

        bots::store::create(
            &db,
            sample_bot(&long_handle, BotPermission::Review),
            &no_lack,
        )
        .unwrap();
        let mut wf = workflow_catalog::builtin_workflows().remove(2);
        wf.id = long_wf_id.clone();
        workflow_catalog::create(&db, wf.clone()).unwrap();
        save_recipe_templates(
            &db,
            &[RecipeTemplate {
                name: long_tpl_name.clone(),
                recipe: default_recipe(),
            }],
        )
        .unwrap();

        let bundle = PortableBundle {
            bots: vec![sample_bot(&long_handle, BotPermission::Review)],
            workflows: vec![wf],
            recipe_templates: vec![RecipeTemplate {
                name: long_tpl_name.clone(),
                recipe: default_recipe(),
            }],
            ..PortableBundle::default()
        };
        let raw = serde_json::to_string(&bundle).unwrap();

        let first = apply_import(
            &db,
            &raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Rename,
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_eq!(first.imported_bots.len(), 1);
        assert!(first.imported_bots[0].len() <= bots::model::MAX_HANDLE_CHARS);
        assert!(bots::model::is_valid_handle(&first.imported_bots[0]));
        assert_eq!(first.imported_workflows.len(), 1);
        assert!(first.imported_workflows[0].len() <= MAX_WORKFLOW_ID_LEN);
        assert!(workflow_catalog::validate_id(&first.imported_workflows[0]).is_ok());
        assert_eq!(first.imported_recipe_templates.len(), 1);
        assert!(first.imported_recipe_templates[0].chars().count() <= MAX_TEMPLATE_NAME_CHARS);

        // A second rename (hitting -imported-2 / (imported 2)) also stays within limits.
        let second = apply_import(
            &db,
            &raw,
            &BundleImportOptions {
                conflict_resolution: ConflictResolution::Rename,
                ..BundleImportOptions::default()
            },
            &no_lack,
        )
        .unwrap();
        assert_ne!(second.imported_bots[0], first.imported_bots[0]);
        assert!(second.imported_bots[0].len() <= bots::model::MAX_HANDLE_CHARS);
        assert_ne!(second.imported_workflows[0], first.imported_workflows[0]);
        assert!(second.imported_workflows[0].len() <= MAX_WORKFLOW_ID_LEN);
        assert_ne!(
            second.imported_recipe_templates[0],
            first.imported_recipe_templates[0]
        );
        assert!(second.imported_recipe_templates[0].chars().count() <= MAX_TEMPLATE_NAME_CHARS);
    }

    #[test]
    fn template_import_checks_name_limit_and_serializes_with_templates_lock() {
        let db = Database::open_in_memory().unwrap();
        let too_long = "x".repeat(MAX_TEMPLATE_NAME_CHARS + 1);
        let raw = serde_json::to_string(&PortableBundle {
            recipe_templates: vec![RecipeTemplate {
                name: too_long.clone(),
                recipe: default_recipe(),
            }],
            ..PortableBundle::default()
        })
        .unwrap();

        let preview = preview_import(&db, &raw).unwrap();
        assert!(preview.has_errors);
        assert!(!preview.recipe_templates[0].issues.is_empty());

        let res = apply_import(&db, &raw, &BundleImportOptions::default(), &|_| false).unwrap();
        assert!(res.imported_recipe_templates.is_empty());
        assert_eq!(res.skipped_recipe_templates, vec![too_long]);

        // Concurrency: parallel bundle imports and direct `save_template` calls lose nothing.
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join("claudette.db"));
        {
            let init_db = Database::open(&path).unwrap();
            templates::save_template(&init_db, "Base", default_recipe()).unwrap();
        }
        let mut handles = Vec::new();
        for i in 0..4 {
            let path = Arc::clone(&path);
            handles.push(std::thread::spawn(move || {
                let db = Database::open(&path).unwrap();
                let raw = serde_json::to_string(&PortableBundle {
                    recipe_templates: vec![RecipeTemplate {
                        name: format!("Imported {i}"),
                        recipe: default_recipe(),
                    }],
                    ..PortableBundle::default()
                })
                .unwrap();
                apply_import(&db, &raw, &BundleImportOptions::default(), &|_| false).unwrap();
            }));
        }
        for i in 0..4 {
            let path = Arc::clone(&path);
            handles.push(std::thread::spawn(move || {
                let db = Database::open(&path).unwrap();
                templates::save_template(&db, &format!("Direct {i}"), default_recipe()).unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let final_db = Database::open(&path).unwrap();
        assert_eq!(load_recipe_templates(&final_db).unwrap().len(), 9);
    }

    #[test]
    fn export_takes_the_picked_builtin_or_repository_row_even_when_overridden() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(".claudette.json"),
            serde_json::json!({
                "bots": [{
                    "handle": "reviewer",
                    "name": "Repo Reviewer",
                    "instructions": { "inline": "Repo instructions" }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let wf_dir = dir.path().join(REPO_WORKFLOWS_DIR);
        fs::create_dir_all(&wf_dir).unwrap();
        let mut repo_wf = workflow_catalog::builtin_workflows().remove(2);
        repo_wf.id = "quick-review".into();
        repo_wf.defaults.failed.retry = 4;
        fs::write(
            wf_dir.join("quick-review.json"),
            serde_json::to_string(&repo_wf).unwrap(),
        )
        .unwrap();

        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&sample_repo("r1", dir.path(), "my-repo"))
            .unwrap();

        // Create app overrides for both `reviewer` and `quick-review`.
        let mut app_bot = sample_bot("reviewer", BotPermission::Standard);
        app_bot.name = "My App Reviewer".into();
        bots::store::create(&db, app_bot, &|_| false).unwrap();

        let mut app_wf = workflow_catalog::builtin_workflows().remove(2);
        app_wf.id = "quick-review".into();
        app_wf.defaults.failed.retry = 9;
        workflow_catalog::create(&db, app_wf).unwrap();

        // Picking the built-in rows exports the built-ins, not the app overrides.
        let exported_builtins = export_bundle(
            &db,
            &ExportSelection {
                bots: vec![BotExportRef {
                    handle: "reviewer".into(),
                    source: Some(BotSource::Builtin),
                }],
                workflows: vec![WorkflowExportRef {
                    id: "quick-review".into(),
                    source: Some(WorkflowSource::Builtin),
                    origin_path: None,
                }],
                repository_id: Some("r1".into()),
                ..ExportSelection::default()
            },
        )
        .unwrap();
        assert_eq!(exported_builtins.bots[0].name, "Reviewer");
        assert_eq!(exported_builtins.workflows[0].defaults.failed.retry, 1);

        // Picking the repository rows exports the repository rows, not the app overrides.
        let exported_repo = export_bundle(
            &db,
            &ExportSelection {
                bots: vec![BotExportRef {
                    handle: "reviewer".into(),
                    source: Some(BotSource::Repository),
                }],
                workflows: vec![WorkflowExportRef {
                    id: "quick-review".into(),
                    source: Some(WorkflowSource::Repository),
                    origin_path: Some(format!("{REPO_WORKFLOWS_DIR}/quick-review.json")),
                }],
                repository_id: Some("r1".into()),
                ..ExportSelection::default()
            },
        )
        .unwrap();
        assert_eq!(exported_repo.bots[0].name, "Repo Reviewer");
        assert_eq!(exported_repo.workflows[0].defaults.failed.retry, 4);
    }

    #[test]
    fn leniently_parses_single_standalone_workflow_json() {
        let db = Database::open_in_memory().unwrap();
        let wf = workflow_catalog::builtin_workflows().remove(0);
        let raw = serde_json::to_string(&wf).unwrap();
        let preview = preview_import(&db, &raw).unwrap();
        assert_eq!(preview.workflows.len(), 1);
        assert_eq!(preview.workflows[0].id, wf.id);
        assert!(preview.workflows[0].conflict);
        assert_eq!(
            preview.workflows[0].conflicts,
            vec![ImportConflict::Builtin]
        );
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
        assert_eq!(imported.definition, Some(def));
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
