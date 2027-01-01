//! Saving what the owner typed in the editor, which approves the commands in
//! it (see [`approval`](crate::workflow::approval)).
//!
//! Only the app window's commands may call these two. Everything else, such
//! as an import or Claudette Chat, saves with `create`, `save` or
//! `put_in_tx`, which never approve. And typing approves only what was typed:
//! not the commands that were already there and nobody approved.

use serde::{Deserialize, Serialize};

use super::{
    Definition, Expected, WorkflowCatalogError, WorkflowSource, builtin_workflows, change, checked,
    id_key, parse_entry, position, push_new, save,
};
use crate::db::Database;
use crate::workflow::approval;

/// What a new workflow began as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StartedFrom {
    /// Nothing: the owner typed all of it.
    Blank,
    /// A copy of another workflow.
    Copy {
        source: WorkflowSource,
        id: String,
        /// The copied version's `ListedWorkflow::shown_revision`.
        shown_revision: Option<String>,
    },
}

/// Save a new app workflow from the editor. Its commands are approved if it
/// began blank, or as a copy of one that could run. One that does not say
/// what it began as is not approved.
pub fn create_typed(
    db: &Database,
    def: Definition,
    from: Option<&StartedFrom>,
) -> Result<Definition, WorkflowCatalogError> {
    let raw = checked(&def)?;
    change(db, |raws| {
        let typed = match from {
            None => false,
            Some(StartedFrom::Blank) => true,
            Some(StartedFrom::Copy {
                source,
                id,
                shown_revision,
            }) => match source {
                WorkflowSource::Builtin => {
                    let is_it = |w: &Definition| id_key(&w.id) == id_key(id);
                    builtin_workflows().iter().any(is_it)
                }
                WorkflowSource::App => match position(raws, id) {
                    Some(at) => {
                        let entry = parse_entry(*source, raws[at].get(), None, None);
                        entry.shown_revision.is_some()
                            && entry.shown_revision == *shown_revision
                            && may_run(db, entry.definition.as_ref())?
                    }
                    None => false,
                },
                // Someone else's file, also when the owner approved it there.
                WorkflowSource::Repository => false,
            },
        };
        push_new(raws, raw, &def.id)?;
        if typed {
            approval::typed_in_tx(db, &def)?;
        }
        Ok(())
    })?;
    Ok(def)
}

/// Save an edit of the app workflow `original_id` from the editor. Its
/// commands are approved if those of the version it edits were.
///
/// With [`Expected::Anything`] the edit replaces a version the owner may not
/// have read, and began from one that may be gone, so nothing says whose its
/// commands are. They then count as approved only if exactly they were.
pub fn save_typed(
    db: &Database,
    original_id: &str,
    expected: Expected<'_>,
    def: &Definition,
) -> Result<String, WorkflowCatalogError> {
    let raw = checked(def)?;
    let saved = save::revision(&raw);
    change(db, |raws| {
        let edited = match (expected, position(raws, original_id)) {
            (Expected::Revision(_), Some(at)) => {
                let entry = parse_entry(WorkflowSource::App, raws[at].get(), None, None);
                may_run(db, entry.definition.as_ref())?
            }
            _ => false,
        };
        save::replace(db, raws, original_id, expected, raw, &def.id)?;
        if edited {
            approval::typed_in_tx(db, def)?;
        }
        Ok(())
    })?;
    Ok(saved)
}

/// Whether the commands of the stored app workflow `def` may run. One that
/// cannot be read has commands nobody saw.
fn may_run(db: &Database, def: Option<&Definition>) -> Result<bool, WorkflowCatalogError> {
    match def {
        Some(def) => Ok(approval::of(db, WorkflowSource::App, None, def)?
            .status
            .may_run()),
        None => Ok(false),
    }
}
