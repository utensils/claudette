//! Tauri commands for exporting and importing portable Claudette bundles
//! (Bots, Workflows, Factory Recipe Templates, and Factory Blueprints).
//!
//! Thin wrappers over `claudette::bundle`, plus size-capped UTF-8 `.json` file
//! helpers used together with `@tauri-apps/plugin-dialog`.

use std::fs;
use std::path::Path;

use tauri::State;

use claudette::bundle::{
    self, BundleError, BundleImportOptions, BundleImportPreview, BundleImportResult,
    ExportSelection, MAX_BUNDLE_BYTES,
};
use claudette::db::Database;
use claudette::model::RecipeAgent;

use super::factory::manage::{CmdResult, CommandError};
use crate::state::AppState;

fn command_error(e: BundleError) -> CommandError {
    CommandError::new(e.code(), e.to_string())
}

fn open_db(state: &AppState) -> CmdResult<Database> {
    Database::open(&state.db_path).map_err(|e| command_error(BundleError::Storage(e.to_string())))
}

fn lacks_commands(db: &Database) -> impl Fn(&RecipeAgent) -> bool + '_ {
    move |agent| {
        super::agent_backends::lacks_slash_commands(
            db,
            agent.backend_id.as_deref(),
            agent.model.as_deref(),
        )
    }
}

/// Export selected items as pretty-printed JSON.
#[tauri::command]
pub async fn export_claudette_bundle(
    selection: ExportSelection,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let db = open_db(&state)?;
    let bundle = bundle::export_bundle(&db, &selection).map_err(command_error)?;
    serde_json::to_string_pretty(&bundle)
        .map_err(|e| command_error(BundleError::Storage(e.to_string())))
}

/// Preview and validate a bundle JSON string without modifying the database.
#[tauri::command]
pub async fn preview_claudette_bundle_import(
    raw_json: String,
    state: State<'_, AppState>,
) -> CmdResult<BundleImportPreview> {
    let db = open_db(&state)?;
    bundle::preview_import(&db, &raw_json).map_err(command_error)
}

/// Apply an import bundle using the caller's conflict resolution and filters.
#[tauri::command]
pub async fn apply_claudette_bundle_import(
    raw_json: String,
    options: Option<BundleImportOptions>,
    state: State<'_, AppState>,
) -> CmdResult<BundleImportResult> {
    let db = open_db(&state)?;
    let opts = options.unwrap_or_default();
    bundle::apply_import(&db, &raw_json, &opts, &lacks_commands(&db)).map_err(command_error)
}

/// Write a serialized bundle JSON string to a user-chosen file path.
#[tauri::command]
pub async fn write_bundle_file(path: String, contents: String) -> CmdResult<()> {
    if contents.len() > MAX_BUNDLE_BYTES {
        return Err(command_error(BundleError::Invalid(format!(
            "bundle exceeds maximum size of {MAX_BUNDLE_BYTES} bytes"
        ))));
    }
    let target = Path::new(&path);
    fs::write(target, contents.as_bytes())
        .map_err(|e| command_error(BundleError::Storage(format!("failed to write file: {e}"))))
}

/// Read a UTF-8 bundle JSON file selected by the user (capped at 2 MiB).
#[tauri::command]
pub async fn read_bundle_file(path: String) -> CmdResult<String> {
    let target = Path::new(&path);
    let meta = fs::metadata(target)
        .map_err(|e| command_error(BundleError::Storage(format!("failed to read file: {e}"))))?;
    if meta.len() as usize > MAX_BUNDLE_BYTES {
        return Err(command_error(BundleError::Parse(format!(
            "file exceeds maximum bundle size of {MAX_BUNDLE_BYTES} bytes"
        ))));
    }
    fs::read_to_string(target).map_err(|e| {
        command_error(BundleError::Parse(format!(
            "failed to read UTF-8 file: {e}"
        )))
    })
}
