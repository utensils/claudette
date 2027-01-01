//! The id and shown name each imported bot and workflow is saved with. The
//! preview and the import both ask here, so what one shows the other saves.

use serde::Serialize;

use super::ConflictResolution;
use super::conflict::InUse;
use super::names::Naming;

/// What an item is saved as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedAs {
    /// A bot's handle or a workflow's id.
    pub id: String,
    /// A bot's name or a workflow's title; `None` if the workflow has none.
    pub title: Option<String>,
}

/// What an item is saved as where it gets a new id, under each policy that can
/// give it one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Renames {
    pub rename: Option<SavedAs>,
    pub overwrite: Option<SavedAs>,
}

/// Places the items of one kind, in the order of the bundle.
pub(super) struct Placer {
    ids: Naming,
    titles: Naming,
}

impl Placer {
    /// `bundle`: the names of all the bundle's bots, so that no copy is given
    /// the name of a later one.
    pub(super) fn bots<'a>(
        policy: ConflictResolution,
        in_use: &'a InUse,
        bundle: impl Iterator<Item = &'a str>,
    ) -> Self {
        let names = in_use.bot_names.iter().map(String::as_str);
        Self {
            ids: Naming::bots(policy, in_use.bots.keys()),
            titles: Naming::bot_names(names.chain(bundle)),
        }
    }

    pub(super) fn workflows<'a>(
        policy: ConflictResolution,
        in_use: &'a InUse,
        bundle: impl Iterator<Item = &'a str>,
    ) -> Self {
        let titles = in_use.workflow_titles.iter().map(String::as_str);
        Self {
            ids: Naming::workflows(policy, in_use.workflows.keys()),
            titles: Naming::workflow_titles(titles.chain(bundle)),
        }
    }

    /// `None` to skip the item. The title changes only with the id, and an
    /// item without one is not given one.
    pub(super) fn place(&mut self, id: &str, title: Option<&str>) -> Option<SavedAs> {
        let saved_id = self.ids.place(id)?;
        let renamed = saved_id != id;
        let title = title.map(|title| {
            if renamed && !title.trim().is_empty() {
                self.titles.place_copy(title)
            } else {
                title.to_string()
            }
        });
        Some(SavedAs {
            id: saved_id,
            title,
        })
    }

    /// `place`, for an item that gets a new id only.
    pub(super) fn renamed(&mut self, id: &str, title: Option<&str>) -> Option<SavedAs> {
        self.place(id, title).filter(|saved| saved.id != id)
    }
}
