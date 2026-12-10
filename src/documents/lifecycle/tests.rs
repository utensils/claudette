//! Lifecycle invariants (#1215): one test each.

use tempfile::TempDir;

use super::*;
use crate::db::Database;
use crate::db::test_support::setup_db_with_workspace;
use crate::documents::store::DocumentStore;
use crate::model::{
    DocumentAuthor, DocumentEdit, DocumentLinkKind, NewDocument, WriteOrigin, WriteSource,
};

use DocumentStatus::*;

fn agent() -> WriteOrigin {
    WriteOrigin {
        source: WriteSource::Mcp,
        author: DocumentAuthor {
            harness: Some("claude_code".into()),
            workspace_id: Some("w1".into()),
            ..Default::default()
        },
    }
}

struct Fixture {
    db: Database,
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            db: setup_db_with_workspace(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn store(&self) -> DocumentStore<'_> {
        DocumentStore::new(&self.db, self.dir.path().to_path_buf())
    }

    fn create(&self, title: &str) -> String {
        self.store()
            .create(
                &NewDocument {
                    title: Some(title.into()),
                    html: format!("<p>{title}</p>"),
                    ..Default::default()
                },
                &agent(),
            )
            .unwrap()
            .document
            .id
    }

    /// The user accepts the version that is current.
    fn accept(&self, id: &str) -> Result<DocumentAcceptResult, DocumentError> {
        let v = self.get(id).current_version;
        self.store().accept(id, v)
    }

    fn get(&self, id: &str) -> Document {
        self.store().get(id).unwrap()
    }

    fn set_status(&self, id: &str, status: DocumentStatus) -> Result<(), DocumentError> {
        self.store()
            .update_meta(
                id,
                &DocumentMetaUpdate {
                    status: Some(status),
                    ..Default::default()
                },
            )
            .map(|_| ())
    }

    fn set_supersedes(&self, id: &str, older: &str) {
        self.store()
            .update_meta(
                id,
                &DocumentMetaUpdate {
                    supersedes: Some(older.into()),
                    ..Default::default()
                },
            )
            .unwrap();
    }

    fn edit(&self, id: &str) -> crate::model::DocumentWriteResult {
        let d = self.get(id);
        self.store()
            .edit(
                id,
                d.current_version,
                &[DocumentEdit {
                    old_string: "</p>".into(),
                    new_string: ".</p>".into(),
                }],
                Some("tweak"),
                &agent(),
            )
            .unwrap()
    }
}

/// Every (current, requested) pair of the agent/CLI table in the spec.
#[test]
fn agent_transition_table() {
    use StatusChange::*;
    let cases = [
        (Draft, Draft, Some(Unchanged)),
        (Draft, InReview, Some(Set(InReview))),
        (Draft, Accepted, Some(Propose)),
        (Draft, Superseded, None),
        (InReview, Draft, Some(Set(Draft))),
        (InReview, InReview, Some(Unchanged)),
        (InReview, Accepted, Some(Propose)),
        (InReview, Superseded, None),
        (Accepted, Draft, None),
        (Accepted, InReview, None),
        (Accepted, Accepted, Some(Unchanged)),
        (Accepted, Superseded, None),
        (Superseded, Draft, None),
        (Superseded, InReview, None),
        (Superseded, Accepted, None),
        (Superseded, Superseded, None),
    ];
    for (current, requested, want) in cases {
        let got = requested_status(current, requested);
        match want {
            Some(w) => assert_eq!(got.unwrap(), w, "{current:?} -> {requested:?}"),
            None => assert!(
                matches!(
                    got,
                    Err(DocumentError::Invalid {
                        field: "status",
                        ..
                    })
                ),
                "{current:?} -> {requested:?} should be refused"
            ),
        }
    }
}

/// Through the store: asking for accepted records a proposal and a notice
/// and leaves the status; draft clears the proposal; nothing an agent
/// sends can write accepted.
#[test]
fn asking_for_accepted_only_proposes_it() {
    let f = Fixture::new();
    let id = f.create("Plan");
    f.set_status(&id, InReview).unwrap();
    let r = f
        .store()
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                status: Some(Accepted),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(r.document.status, InReview);
    assert_eq!(r.document.proposed_status, Some(Accepted));
    assert!(r.notice.unwrap().contains("Only the user can accept"));
    assert_eq!(r.document.accepted_at, None);

    f.set_status(&id, Draft).unwrap();
    let d = f.get(&id);
    assert_eq!((d.status, d.proposed_status), (Draft, None));

    let err = f.set_status(&id, Superseded).unwrap_err();
    assert!(matches!(
        err,
        DocumentError::Invalid {
            field: "status",
            ..
        }
    ));
    assert_eq!(f.get(&id).status, Draft);
}

/// The user's accept records when and which version, clears the proposal,
/// and refuses a second accept.
#[test]
fn accept_records_the_version_and_refuses_twice() {
    let f = Fixture::new();
    let id = f.create("Plan");
    f.edit(&id);
    f.set_status(&id, Accepted).unwrap();
    let r = f.accept(&id).unwrap();
    assert_eq!(r.document.status, Accepted);
    assert_eq!(r.document.proposed_status, None);
    assert_eq!(r.document.accepted_version, Some(2));
    assert!(r.document.accepted_at.is_some());
    assert_eq!(r.superseded, None);

    let err = f.accept(&id).unwrap_err();
    assert!(matches!(
        err,
        DocumentError::Invalid {
            field: "status",
            ..
        }
    ));
    // ...and the agent rules cannot move it.
    assert!(f.set_status(&id, InReview).is_err());
    assert!(f.set_status(&id, Draft).is_err());
}

/// Accepting a document that supersedes another links both ways.
#[test]
fn accept_with_supersedes_links_both_documents() {
    let f = Fixture::new();
    let old = f.create("Old");
    let new = f.create("New");
    f.set_supersedes(&new, &old);

    let r = f.accept(&new).unwrap();
    let older = r.superseded.expect("the older document comes back");
    assert_eq!(older.id, old);
    assert_eq!(older.status, Superseded);
    assert_eq!(older.superseded_by.as_deref(), Some(new.as_str()));
    assert_eq!(f.get(&old).superseded_by.as_deref(), Some(new.as_str()));
    assert_eq!(f.get(&new).status, Accepted);
    // A superseded document cannot be accepted or have its status changed.
    assert!(f.accept(&old).is_err());
    assert!(f.set_status(&old, InReview).is_err());
}

/// The supersede and the accept are one transaction: when the second write
/// fails, the first is rolled back too.
#[test]
fn accept_with_supersedes_is_atomic() {
    let f = Fixture::new();
    let old = f.create("Old");
    let new = f.create("New");
    f.set_supersedes(&new, &old);
    // Same connection as the store, so the temp trigger applies to it.
    f.db.documents_conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_accept BEFORE UPDATE OF status ON documents
             WHEN NEW.status = 'accepted'
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();

    assert!(f.accept(&new).is_err());
    let older = f.get(&old);
    assert_eq!(older.status, Draft);
    assert_eq!(older.superseded_by, None);
    assert_eq!(f.get(&new).status, Draft);
}

/// An older document already superseded by a different one blocks the
/// accept, and nothing changes.
#[test]
fn accept_is_refused_when_the_older_one_is_superseded_by_another() {
    let f = Fixture::new();
    let old = f.create("Old");
    let first = f.create("First");
    let second = f.create("Second");
    f.set_supersedes(&first, &old);
    f.set_supersedes(&second, &old);
    f.accept(&first).unwrap();

    let err = f.accept(&second).unwrap_err();
    assert!(
        matches!(
            err,
            DocumentError::Invalid {
                field: "supersedes",
                ..
            }
        ),
        "{err}"
    );
    assert_eq!(f.get(&second).status, Draft);
    assert_eq!(f.get(&old).superseded_by.as_deref(), Some(first.as_str()));
}

/// Re-accepting a document after an edit keeps its own supersede link.
#[test]
fn reaccept_after_an_edit_keeps_the_supersede() {
    let f = Fixture::new();
    let old = f.create("Old");
    let new = f.create("New");
    f.set_supersedes(&new, &old);
    f.accept(&new).unwrap();
    f.edit(&new);
    let r = f.accept(&new).unwrap();
    assert_eq!(r.document.accepted_version, Some(2));
    assert_eq!(
        r.superseded.unwrap().superseded_by.as_deref(),
        Some(new.as_str())
    );
}

/// A `supersedes` that names a document that no longer exists does not
/// block the accept.
#[test]
fn accept_goes_ahead_when_the_older_one_is_gone() {
    let f = Fixture::new();
    let new = f.create("New");
    let gone = uuid::Uuid::new_v4().to_string();
    f.db.documents_conn()
        .execute(
            "UPDATE documents SET supersedes = ?2 WHERE id = ?1",
            params![new, gone],
        )
        .unwrap();
    let r = f.accept(&new).unwrap();
    assert_eq!(r.document.status, Accepted);
    assert_eq!(r.superseded, None);
}

/// A content write on an accepted document returns it to in-review and
/// says so; on a superseded one the status stays.
#[test]
fn editing_an_accepted_document_returns_it_to_review() {
    let f = Fixture::new();
    let old = f.create("Old");
    let new = f.create("New");
    f.set_supersedes(&new, &old);
    f.accept(&new).unwrap();

    let r = f.edit(&new);
    assert!(r.returned_to_review);
    assert_eq!(r.document.status, InReview);
    // The last acceptance stays on record.
    assert_eq!(r.document.accepted_version, Some(1));

    let r = f.edit(&new);
    assert!(
        !r.returned_to_review,
        "only the first edit after accept says so"
    );

    let r = f.edit(&old);
    assert!(!r.returned_to_review);
    assert_eq!(r.document.status, Superseded);
}

/// `supersedes` names another existing document by id and is fixed once
/// the document is accepted.
#[test]
fn supersedes_must_name_another_document_and_is_fixed_after_accept() {
    let f = Fixture::new();
    let old = f.create("Old");
    let new = f.create("New");
    let set = |target: &str| {
        f.store().update_meta(
            &new,
            &DocumentMetaUpdate {
                supersedes: Some(target.into()),
                ..Default::default()
            },
        )
    };
    for bad in [new.as_str(), "not-an-id", &uuid::Uuid::new_v4().to_string()] {
        assert!(
            matches!(
                set(bad).unwrap_err(),
                DocumentError::Invalid {
                    field: "supersedes",
                    ..
                }
            ),
            "{bad}"
        );
    }
    set(&old).unwrap();
    f.accept(&new).unwrap();
    assert!(set("").is_err());
    // Re-sending the same value is not a change.
    assert!(set(&old).is_ok());
}

/// The metadata fields are validated, stored and read back.
#[test]
fn metadata_round_trips() {
    let f = Fixture::new();
    let other = f.create("Other");
    let id = f.create("Plan");
    let r = f
        .store()
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                author: Some(" Sam ".into()),
                audience: Some("Ops".into()),
                reviewers: Some(vec!["Ana".into(), "ana".into()]),
                links: Some(vec![
                    DocumentLink {
                        kind: DocumentLinkKind::Document,
                        target: other.to_uppercase(),
                        label: Some("Prior".into()),
                    },
                    DocumentLink {
                        kind: DocumentLinkKind::Url,
                        target: "https://example.com".into(),
                        label: None,
                    },
                ]),
                ..Default::default()
            },
        )
        .unwrap();
    let d = f.get(&id);
    assert_eq!(d, r.document);
    assert_eq!(d.author.as_deref(), Some("Sam"));
    assert_eq!(d.audience.as_deref(), Some("Ops"));
    assert_eq!(d.reviewers, vec!["Ana"]);
    assert_eq!(d.links[0].target, other);
    // Wire name of `audience` is `for`.
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(json["for"], "Ops");
    assert_eq!(json["status"], "draft");

    // A url link that is not https is refused, and nothing is written.
    let err = f
        .store()
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                author: Some("Changed".into()),
                links: Some(vec![DocumentLink {
                    kind: DocumentLinkKind::Url,
                    target: "http://example.com".into(),
                    label: None,
                }]),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(matches!(err, DocumentError::Invalid { field: "links", .. }));
    assert_eq!(f.get(&id).author.as_deref(), Some("Sam"));

    // An empty string clears a text field.
    f.store()
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                author: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(f.get(&id).author, None);
}

/// The accept names the version the user is viewing; if another one became
/// current since, it is a version conflict and nothing changes.
#[test]
fn accept_of_a_stale_version_is_a_conflict() {
    let f = Fixture::new();
    let id = f.create("Plan");
    f.edit(&id);
    let err = f.store().accept(&id, 1).unwrap_err();
    match err {
        DocumentError::Conflict(c) => {
            assert_eq!((c.base_version, c.current_version), (1, 2));
        }
        other => panic!("expected a conflict, got {other}"),
    }
    assert_eq!(f.get(&id).status, Draft);
    assert_eq!(
        f.store().accept(&id, 2).unwrap().document.accepted_version,
        Some(2)
    );
}

/// The `supersedes` freeze outlives the return to review: after the user
/// accepts A (superseding B) and an agent edits A, `supersedes` can be
/// neither changed nor cleared.
#[test]
fn supersedes_stays_fixed_after_an_edit_reopens_review() {
    let f = Fixture::new();
    let b = f.create("B");
    let c = f.create("C");
    let a = f.create("A");
    f.set_supersedes(&a, &b);
    f.accept(&a).unwrap();
    f.edit(&a);
    assert_eq!(f.get(&a).status, InReview);

    for target in [c.as_str(), ""] {
        let err = f
            .store()
            .update_meta(
                &a,
                &DocumentMetaUpdate {
                    supersedes: Some(target.into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(
            matches!(
                err,
                DocumentError::Invalid {
                    field: "supersedes",
                    ..
                }
            ),
            "{target:?}: {err}"
        );
    }
    assert_eq!(f.get(&a).supersedes.as_deref(), Some(b.as_str()));
    // Re-accepting still supersedes only B.
    let r = f.accept(&a).unwrap();
    assert_eq!(r.superseded.unwrap().id, b);
    assert_eq!(f.get(&c).status, Draft);
}

/// Accepting a document whose older one is itself accepted supersedes it,
/// and the older one's `updated_at` moves.
#[test]
fn accepting_over_an_accepted_document_supersedes_it() {
    let f = Fixture::new();
    let old = f.create("Old");
    f.accept(&old).unwrap();
    let before = f.get(&old).updated_at;
    let new = f.create("New");
    f.set_supersedes(&new, &old);

    let r = f.accept(&new).unwrap();
    let older = r.superseded.unwrap();
    assert_eq!(older.status, Superseded);
    assert_eq!(older.superseded_by.as_deref(), Some(new.as_str()));
    assert!(
        older.updated_at > before,
        "superseded document's updated_at moves"
    );
    // Its own acceptance stays on record.
    assert!(older.accepted_at.is_some());
}

/// Links a newer build stored with an extra field still read; a link of a
/// kind this build does not know is skipped, not the whole list.
#[test]
fn stored_links_read_leniently() {
    let f = Fixture::new();
    let id = f.create("Plan");
    f.db.documents_conn()
        .execute(
            "UPDATE documents SET links = ?2 WHERE id = ?1",
            params![
                id,
                r#"[{"kind":"url","target":"https://a.io","label":"A","pinned":true},
                    {"kind":"ticket","target":"T-1"},
                    {"kind":"workspace","target":"src/x.rs"}]"#
            ],
        )
        .unwrap();
    let links = f.get(&id).links;
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].label.as_deref(), Some("A"));
    assert_eq!(links[1].kind, DocumentLinkKind::Workspace);
}
