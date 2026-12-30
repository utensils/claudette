//! Finding the bots and workflows an export asks for.

use serde::Deserialize;

use super::{BundleError, ExportSelection};
use crate::bots::effective::{self, BotSource, ListedBot};
use crate::bots::model::Bot;
use crate::db::Database;
use crate::workflow::catalog::{self, ListedWorkflow, WorkflowSource};
use crate::workflow::format::Definition;

/// One row of the bot list, overridden or not.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BotRow {
    pub source: BotSource,
    pub handle: String,
    /// Which one, from 0, when its source has several with this handle.
    #[serde(default)]
    pub nth: usize,
}

/// One row of the workflow list, overridden or not.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WorkflowRow {
    pub source: WorkflowSource,
    pub id: String,
    /// Which one, from 0, when its source has several with this id.
    #[serde(default)]
    pub nth: usize,
}

pub(super) fn bots(db: &Database, selection: &ExportSelection) -> Result<Vec<Bot>, BundleError> {
    if selection.bot_handles.is_empty() && selection.bots.is_empty() {
        return Ok(Vec::new());
    }
    let list = effective::list(db, selection.repository_id.as_deref())
        .map_err(|e| BundleError::Storage(e.to_string()))?;
    let row = |r: &BotRow| {
        list.bots
            .iter()
            .filter(|b| b.source == r.source && b.entry.handle == r.handle)
            .nth(r.nth)
    };
    let effective = selection.bot_handles.iter().map(|h| (h, list.find(h)));
    let rows = selection.bots.iter().map(|r| (&r.handle, row(r)));
    effective.chain(rows).map(exported_bot).collect()
}

fn exported_bot((handle, found): (&String, Option<&ListedBot>)) -> Result<Bot, BundleError> {
    let listed = found.ok_or_else(|| BundleError::NotFound(format!("bot {handle:?} not found")))?;
    listed.entry.bot.clone().ok_or_else(|| {
        BundleError::Invalid(format!("bot {handle:?} is unusable and cannot be exported"))
    })
}

pub(super) fn workflows(
    db: &Database,
    selection: &ExportSelection,
) -> Result<Vec<Definition>, BundleError> {
    if selection.workflow_ids.is_empty() && selection.workflows.is_empty() {
        return Ok(Vec::new());
    }
    let list = catalog::list(db, selection.repository_id.as_deref())
        .map_err(|e| BundleError::Storage(e.to_string()))?;
    let row = |r: &WorkflowRow| {
        list.workflows
            .iter()
            .filter(|w| w.source == r.source && w.id == r.id)
            .nth(r.nth)
    };
    let effective = selection.workflow_ids.iter().map(|id| (id, list.find(id)));
    let rows = selection.workflows.iter().map(|r| (&r.id, row(r)));
    effective.chain(rows).map(exported_workflow).collect()
}

fn exported_workflow(
    (id, found): (&String, Option<&ListedWorkflow>),
) -> Result<Definition, BundleError> {
    let listed =
        found.ok_or_else(|| BundleError::NotFound(format!("workflow {id:?} not found")))?;
    listed.definition.clone().ok_or_else(|| {
        BundleError::Invalid(format!(
            "workflow {id:?} is unusable and cannot be exported"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::builtin::builtin_bots;
    use crate::bots::store;
    use crate::bundle::export_bundle;
    use crate::workflow::catalog::builtin_workflows;

    #[test]
    fn exports_the_row_that_was_picked_even_when_it_is_overridden() {
        let db = Database::open_in_memory().unwrap();
        let builtin_bot = builtin_bots().remove(0);
        let mut my_bot = builtin_bot.clone();
        my_bot.name = "Mine".into();
        store::create(&db, my_bot.clone(), &|_| false).unwrap();
        let builtin_flow = builtin_workflows().remove(0);
        let mut my_flow = builtin_flow.clone();
        my_flow.defaults.failed.retry += 1;
        catalog::create(&db, my_flow.clone()).unwrap();

        let export = |source: &str| {
            let selection = serde_json::json!({
                "bots": [{ "source": source, "handle": my_bot.handle }],
                "workflows": [{ "source": source, "id": my_flow.id }],
            });
            export_bundle(&db, &serde_json::from_value(selection).unwrap()).unwrap()
        };
        let builtin = export("builtin");
        assert_eq!(builtin.bots, [builtin_bot]);
        assert_eq!(builtin.workflows, [builtin_flow]);
        let mine = export("app");
        assert_eq!(mine.bots, [my_bot]);
        assert_eq!(mine.workflows, [my_flow]);
    }
}
