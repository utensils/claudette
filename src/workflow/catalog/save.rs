//! Saving over or deleting an app workflow only in the version its writer read.

use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

use super::{Definition, WorkflowCatalogError, change, checked, id_key, missing, position};
use crate::db::Database;
use crate::workflow::approval;

/// What a writer expects to find stored under the id it saves or deletes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expected<'a> {
    /// No workflow yet.
    Nothing,
    /// The version it read, by its `ListedWorkflow::revision`.
    Revision(&'a str),
    /// Whatever is there, or nothing: someone chose to replace it.
    Anything,
}

/// Names one stored version of a workflow. It covers the stored text, so
/// fields this version of the app does not know count too.
pub(super) fn revision(raw: &RawValue) -> String {
    digest(raw.get())
}

pub(super) fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

impl Expected<'_> {
    fn check(self, id: &str, stored: Option<&RawValue>) -> Result<(), WorkflowCatalogError> {
        let as_expected = match (stored, self) {
            (_, Self::Anything) | (None, Self::Nothing) => true,
            (Some(stored), Self::Revision(read)) => revision(stored) == read,
            (None, Self::Revision(_)) | (Some(_), Self::Nothing) => false,
        };
        if as_expected {
            Ok(())
        } else {
            Err(WorkflowCatalogError::Changed(id.to_string()))
        }
    }
}

/// Save `def` in place of the app workflow `original_id`, or as a new one,
/// if what is stored is `expected`. Returns the revision saved.
pub fn save(
    db: &Database,
    original_id: &str,
    expected: Expected<'_>,
    def: &Definition,
) -> Result<String, WorkflowCatalogError> {
    let raw = checked(def)?;
    let saved = revision(&raw);
    // The version is read and replaced in one transaction, so no other save
    // can come between.
    change(db, |raws| {
        replace(db, raws, original_id, expected, raw, &def.id)
    })?;
    Ok(saved)
}

/// Put `raw`, the workflow `id`, in place of `original_id`, in the transaction
/// that read `raws`.
pub(super) fn replace(
    db: &Database,
    raws: &mut Vec<Box<RawValue>>,
    original_id: &str,
    expected: Expected<'_>,
    raw: Box<RawValue>,
    id: &str,
) -> Result<(), WorkflowCatalogError> {
    let at = position(raws, original_id);
    expected.check(original_id, at.map(|at| &*raws[at]))?;
    if position(raws, id).is_some_and(|other| Some(other) != at) {
        return Err(WorkflowCatalogError::IdTaken(id.to_string()));
    }
    match at {
        Some(at) => raws[at] = raw,
        None => raws.push(raw),
    }
    if id_key(original_id) != id_key(id) {
        approval::forget_in_tx(db, original_id)?;
    }
    Ok(())
}

/// Delete the app workflow `id`, if what is stored is `expected`.
pub fn delete(db: &Database, id: &str, expected: Expected<'_>) -> Result<(), WorkflowCatalogError> {
    change(db, |raws| {
        let at = position(raws, id).ok_or_else(|| missing(id))?;
        expected.check(id, Some(&raws[at]))?;
        raws.remove(at);
        approval::forget_in_tx(db, id)
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::super::*;
    use super::*;

    fn workflow(retry: u32) -> Definition {
        let mut def = builtin_workflows().remove(0);
        def.id = "mine".into();
        def.defaults.failed.retry = retry;
        def
    }

    fn stored(db: &Database) -> ListedWorkflow {
        get(db, None, "mine").unwrap()
    }

    fn changed<T>(result: Result<T, WorkflowCatalogError>) -> bool {
        matches!(result, Err(e) if e.code() == "workflow_changed")
    }

    #[test]
    fn a_save_over_a_newer_version_is_refused_unless_it_was_chosen() {
        let db = Database::open_in_memory().unwrap();
        let first = save(&db, "mine", Expected::Nothing, &workflow(1)).unwrap();
        assert_eq!(stored(&db).revision.as_ref(), Some(&first));
        assert!(changed(save(&db, "mine", Expected::Nothing, &workflow(9))));

        let read = Expected::Revision(&first);
        let second = save(&db, "MINE", read, &workflow(2)).unwrap();
        assert!(changed(save(&db, "mine", read, &workflow(9))));
        assert_eq!(stored(&db).definition, Some(workflow(2)));
        assert_eq!(stored(&db).revision, Some(second.clone()));

        save(&db, "mine", Expected::Anything, &workflow(3)).unwrap();
        assert_eq!(stored(&db).definition, Some(workflow(3)));

        // One deleted meanwhile comes back only when that was chosen.
        delete(&db, "mine", Expected::Anything).unwrap();
        assert!(changed(save(
            &db,
            "mine",
            Expected::Revision(&second),
            &workflow(4)
        )));
        assert!(get(&db, None, "mine").is_err());
        save(&db, "mine", Expected::Anything, &workflow(4)).unwrap();
        assert_eq!(stored(&db).definition, Some(workflow(4)));
    }

    #[test]
    fn a_delete_never_removes_a_version_that_was_not_read() {
        let db = Database::open_in_memory().unwrap();
        let read = save(&db, "mine", Expected::Nothing, &workflow(1)).unwrap();
        let newer = save(&db, "mine", Expected::Revision(&read), &workflow(2)).unwrap();
        for stale in [read.as_str(), ""] {
            assert!(changed(delete(&db, "mine", Expected::Revision(stale))));
        }
        assert_eq!(stored(&db).definition, Some(workflow(2)));
        delete(&db, "mine", Expected::Revision(&newer)).unwrap();
        let again = delete(&db, "mine", Expected::Revision(&newer));
        assert_eq!(again, Err(WorkflowCatalogError::NotFound("mine".into())));
    }

    /// Text people read is part of a version, like the steps.
    #[test]
    fn a_new_title_description_or_time_limit_is_a_new_version() {
        let db = Database::open_in_memory().unwrap();
        let mut def = workflow(1);
        let mut read = save(&db, "mine", Expected::Nothing, &def).unwrap();
        let edits: [fn(&mut Definition); 3] = [
            |d| d.title = Some("New title".into()),
            |d| d.description = Some("New description.".into()),
            |d| {
                let command = d.steps.values_mut().find_map(|step| match step {
                    Step::Command(step) => Some(step),
                    _ => None,
                });
                command.unwrap().timeout_minutes = Some(45);
            },
        ];
        for edit in edits {
            edit(&mut def);
            let saved = save(&db, "mine", Expected::Revision(&read), &def).unwrap();
            assert_ne!(saved, read);
            assert!(changed(save(&db, "mine", Expected::Revision(&read), &def)));
            assert_eq!(stored(&db).definition.as_ref(), Some(&def));
            read = saved;
        }
    }

    #[test]
    fn a_rename_never_replaces_another_workflow() {
        let db = Database::open_in_memory().unwrap();
        let mine = save(&db, "mine", Expected::Nothing, &workflow(1)).unwrap();
        let mut other = workflow(2);
        other.id = "other".into();
        create(&db, other.clone()).unwrap();
        for expected in [Expected::Revision(&mine), Expected::Anything] {
            let renamed = save(&db, "mine", expected, &other);
            assert_eq!(
                renamed,
                Err(WorkflowCatalogError::IdTaken("other".to_string()))
            );
        }
        assert_eq!(stored(&db).definition, Some(workflow(1)));
    }

    /// An entry stored by an earlier version, with other spacing and a field
    /// this one does not know, can be edited, and has one revision until then.
    #[test]
    fn a_workflow_stored_before_revisions_can_be_edited() {
        let db = Database::open_in_memory().unwrap();
        let entry = serde_json::to_string_pretty(&workflow(1)).unwrap();
        db.set_app_setting(APP_WORKFLOWS_SETTING_KEY, &format!("[ {entry} ]"))
            .unwrap();
        let read = stored(&db).revision.unwrap();
        create(&db, builtin_workflows().remove(1)).unwrap();
        assert_eq!(stored(&db).revision.as_ref(), Some(&read));
        save(&db, "mine", Expected::Revision(&read), &workflow(2)).unwrap();
        assert_eq!(stored(&db).definition, Some(workflow(2)));
    }

    #[test]
    fn of_saves_made_at_once_from_one_version_only_one_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Database::open(&path).unwrap();
        for round in 0..10 {
            let _ = delete(&db, "mine", Expected::Anything);
            let read = save(&db, "mine", Expected::Nothing, &workflow(0)).unwrap();
            let start = Barrier::new(4);
            let kept: Vec<u32> = std::thread::scope(|scope| {
                let writers: Vec<_> = (1..=4)
                    .map(|n| {
                        let (path, read, start) = (&path, &read, &start);
                        scope.spawn(move || {
                            let db = Database::open(path).unwrap();
                            start.wait();
                            match save(&db, "mine", Expected::Revision(read), &workflow(n)) {
                                Ok(_) => Some(n),
                                Err(WorkflowCatalogError::Changed(_)) => None,
                                Err(e) => panic!("{e}"),
                            }
                        })
                    })
                    .collect();
                let results = writers.into_iter().filter_map(|w| w.join().unwrap());
                results.collect()
            });
            assert_eq!(kept.len(), 1, "round {round}: {kept:?}");
            assert_eq!(stored(&db).definition, Some(workflow(kept[0])));
        }
    }
}
