use super::*;
use crate::backend::documents::{DocsCmd, DocsUpdate, Library, Opened};
use crate::backend::{Command, Event};
use crate::doc_refs::MessageRef;
use crate::state::tests_support::{session, workspace};

const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

fn setup() -> AppState {
    let mut s = AppState::default();
    s.workspaces.push(workspace("ws"));
    s.sessions.insert("ws".into(), vec![session("cs", "ws")]);
    s.active_session.insert("ws".into(), "cs".into());
    s.selected_workspace = Some("ws".into());
    s.view = View::Workspace;
    s
}

fn docs_cmds(s: &mut AppState) -> Vec<DocsCmd> {
    std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Documents(d) => Some(d),
            _ => None,
        })
        .collect()
}

/// An opened document from a real (tempdir) store, for reducer tests.
fn opened() -> Opened {
    let dir = tempfile::tempdir().unwrap();
    let db = claudette::db::Database::open(&dir.path().join("c.db")).unwrap();
    let store = claudette::documents::store::DocumentStore::new(&db, dir.path().join("d"));
    let ids = crate::backend::documents::seed::seed(&store, None).unwrap();
    crate::backend::documents::open(&store, &ids[0], None).unwrap()
}

#[test]
fn opening_the_library_loads_it_and_stale_results_are_dropped() {
    let mut s = setup();
    apply(&mut s, DocsAction::OpenLibrary(LibraryTab::Documents));
    assert_eq!(s.view, View::Documents);
    let cmds = docs_cmds(&mut s);
    let DocsCmd::LoadLibrary { request: first, .. } = cmds[0] else {
        panic!("{cmds:?}");
    };
    // The search box changes before the first answer lands.
    s.documents.query.query = "latency".into();
    apply(&mut s, DocsAction::Refresh);
    let DocsCmd::LoadLibrary {
        request: second,
        query,
    } = &docs_cmds(&mut s)[0]
    else {
        panic!();
    };
    assert_eq!(query.query, "latency");
    apply_update(
        &mut s,
        DocsUpdate::Library {
            request: first,
            result: Ok(Box::new(Library {
                count: 99,
                ..Library::default()
            })),
        },
    );
    assert!(s.documents.library.data.is_none(), "stale answer ignored");
    s.apply_event(Event::Documents(Box::new(DocsUpdate::Library {
        request: *second,
        result: Ok(Box::new(Library {
            count: 1,
            ..Library::default()
        })),
    })));
    assert_eq!(s.documents.library.data.as_ref().unwrap().count, 1);
    assert!(!s.documents.library.loading);
}

#[test]
fn filters_reload_and_clear() {
    let mut s = setup();
    apply(
        &mut s,
        DocsAction::SetStatusFilter(Some(DocumentStatus::Accepted)),
    );
    apply(&mut s, DocsAction::TogglePinnedOnly);
    assert!(s.documents.filtered());
    let n = docs_cmds(&mut s).len();
    assert_eq!(n, 2);
    apply(&mut s, DocsAction::ClearFilters);
    assert!(!s.documents.filtered());
    let DocsCmd::LoadLibrary { query, .. } = &docs_cmds(&mut s)[0] else {
        panic!();
    };
    assert_eq!(**query, crate::backend::documents::LibraryQuery::default());
}

#[test]
fn open_prefers_the_workspace_pane_and_falls_back_to_the_library() {
    let mut s = setup();
    apply(
        &mut s,
        DocsAction::Open {
            id: ID.into(),
            number: None,
            prefer_pane: true,
        },
    );
    assert_eq!(s.view, View::Workspace);
    assert_eq!(
        s.documents.pane_for("ws").map(|r| r.doc_id.as_str()),
        Some(ID)
    );
    assert!(s.documents.pane_for("other").is_none());
    assert!(matches!(
        docs_cmds(&mut s)[0],
        DocsCmd::Open { number: None, .. }
    ));

    s.selected_workspace = None;
    apply(
        &mut s,
        DocsAction::Open {
            id: ID.into(),
            number: Some(2),
            prefer_pane: true,
        },
    );
    assert_eq!(s.view, View::Documents);
    assert_eq!(s.documents.reader.as_ref().unwrap().number, Some(2));
}

#[test]
fn opened_documents_get_a_preview_and_the_diff_follows_the_version() {
    let mut s = setup();
    apply(
        &mut s,
        DocsAction::Open {
            id: "x".into(),
            number: None,
            prefer_pane: true,
        },
    );
    let DocsCmd::Open { request, .. } = docs_cmds(&mut s)[0] else {
        panic!();
    };
    let o = opened();
    let id = o.document.id.clone();
    s.documents.pane.as_mut().unwrap().doc_id = id.clone();
    apply_update(
        &mut s,
        DocsUpdate::Opened {
            request,
            id: id.clone(),
            result: Ok(Box::new(o)),
        },
    );
    let r = s.documents.pane.as_ref().unwrap();
    assert_eq!(r.shown(), Some(3));
    assert_eq!(r.diff_base(), Some(2));
    let preview = &r.preview.as_ref().unwrap().1;
    assert_eq!(preview.extraction.blocks.len(), 5);

    apply(&mut s, DocsAction::ToggleDiff(Target::Pane));
    let DocsCmd::Diff { from, to, .. } = docs_cmds(&mut s)[0] else {
        panic!();
    };
    assert_eq!((from, to), (2, 3));
    apply(
        &mut s,
        DocsAction::SetDiffFrom {
            target: Target::Pane,
            from: 1,
        },
    );
    let DocsCmd::Diff { from, .. } = docs_cmds(&mut s)[0] else {
        panic!();
    };
    assert_eq!(from, 1);

    // A change to this document re-reads it; others are left alone.
    apply_update(
        &mut s,
        DocsUpdate::Changed {
            ids: vec![id.clone()],
            notice: None,
        },
    );
    assert!(
        docs_cmds(&mut s)
            .iter()
            .any(|c| matches!(c, DocsCmd::Open { id: x, .. } if *x == id))
    );
    apply_update(
        &mut s,
        DocsUpdate::Changed {
            ids: vec!["other".into()],
            notice: None,
        },
    );
    assert!(
        !docs_cmds(&mut s)
            .iter()
            .any(|c| matches!(c, DocsCmd::Open { .. }))
    );
}

#[test]
fn selecting_a_section_and_asking_adds_a_quoted_pill() {
    let mut s = setup();
    let o = opened();
    let mut r = Reader::new(o.document.id.clone(), Some("ws".into()), None);
    r.preview = Some((
        o.content.version.id.clone(),
        Arc::new(Preview::parse(&o.content.html)),
    ));
    let quote = r.preview.as_ref().unwrap().1.quote(1);
    r.opened.data = Some(Box::new(o.clone()));
    s.documents.pane = Some(r);
    apply(
        &mut s,
        DocsAction::Select {
            target: Target::Pane,
            section: Some(1),
        },
    );
    assert_eq!(s.documents.pane.as_ref().unwrap().selected, Some(1));
    apply(
        &mut s,
        DocsAction::AskAbout {
            doc_id: o.document.id.clone(),
            title: o.document.title.clone(),
            version: 3,
            quote: quote.clone(),
        },
    );
    let refs = &s.documents.refs["cs"];
    assert_eq!(refs.len(), 1);
    let MessageRef::Doc(d) = &refs[0] else {
        panic!();
    };
    assert_eq!(d.quote, quote);
    assert_eq!(d.version, 3);
    // The same pill twice is refused, with a toast.
    apply(
        &mut s,
        DocsAction::AskAbout {
            doc_id: o.document.id.clone(),
            title: o.document.title.clone(),
            version: 3,
            quote,
        },
    );
    assert_eq!(s.documents.refs["cs"].len(), 1);
}

#[test]
fn block_choose_becomes_a_choice_pill_and_send_composes_it() {
    let mut s = setup();
    apply_block_intent(
        &mut s,
        crate::ui::blocks::BlockIntent::Choose {
            chat_session_id: "cs".into(),
            document: None,
            option_id: "a".into(),
            option_name: "Redis".into(),
            caption: "Pick a session cache".into(),
        },
    );
    apply_block_intent(
        &mut s,
        crate::ui::blocks::BlockIntent::Choose {
            chat_session_id: "cs".into(),
            document: None,
            option_id: "b".into(),
            option_name: "Memcached".into(),
            caption: "Pick a session cache".into(),
        },
    );
    assert_eq!(s.documents.refs["cs"].len(), 1, "one answer per block");
    // Pills alone are enough to send.
    assert!(s.start_turn("ws", "cs"));
    let prompt = s
        .outbox
        .iter()
        .find_map(|c| match c {
            Command::SendMessage { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .unwrap();
    assert!(prompt.starts_with("<claudette-choice>\n"));
    assert!(prompt.contains("\"option_id\":\"b\""));
    assert!(!s.documents.refs.contains_key("cs"), "pills clear on send");
    let (text, refs) = crate::doc_refs::parse_message_refs(&prompt);
    assert_eq!(text, "");
    assert_eq!(refs.len(), 1);
}

#[test]
fn typed_text_comes_first_and_slash_commands_with_pills_are_sent() {
    let mut s = setup();
    s.documents.refs.insert(
        "cs".into(),
        vec![MessageRef::Doc(
            crate::doc_refs::make_doc_ref(ID, "Plan", 2, None).unwrap(),
        )],
    );
    s.composer("cs").text = "Summarize this".into();
    assert!(s.start_turn("ws", "cs"));
    let prompt = s
        .outbox
        .iter()
        .find_map(|c| match c {
            Command::SendMessage { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .unwrap();
    assert!(prompt.starts_with("Summarize this\n\n<claudette-document-ref>\n"));
}

#[test]
fn accept_in_reply_appends_to_the_draft() {
    let mut s = setup();
    s.composer("cs").text = "Looks good.".into();
    apply_block_intent(
        &mut s,
        crate::ui::blocks::BlockIntent::AcceptDecision {
            chat_session_id: "cs".into(),
            document: None,
            decided: "Use Redis".into(),
        },
    );
    assert_eq!(
        s.composer("cs").text,
        "Looks good.\n\nI accept this decision: Use Redis"
    );
}

#[test]
fn closing_and_moving_readers() {
    let mut s = setup();
    s.documents.reader = Some(Reader::new(ID.into(), None, None));
    apply(&mut s, DocsAction::OpenBesideChat);
    assert!(s.documents.reader.is_none());
    assert_eq!(
        s.documents.pane_for("ws").map(|r| r.doc_id.as_str()),
        Some(ID)
    );
    apply(&mut s, DocsAction::Close(Target::Pane));
    assert!(s.documents.pane.is_none());
    apply(
        &mut s,
        DocsAction::RemoveRef {
            chat_session_id: "cs".into(),
            index: 3,
        },
    );
}

#[test]
fn status_actions_go_to_the_backend() {
    let mut s = setup();
    apply(
        &mut s,
        DocsAction::SetStatus {
            id: ID.into(),
            status: DocumentStatus::Accepted,
            expected_version: 2,
        },
    );
    assert!(matches!(
        docs_cmds(&mut s)[0],
        DocsCmd::SetStatus {
            status: DocumentStatus::Accepted,
            expected_version: 2,
            ..
        }
    ));
}

#[test]
fn switching_between_source_and_compare_shows_the_requested_view() {
    let mut s = setup();
    let mut r = Reader::new(ID.into(), None, None);
    r.opened.data = Some(Box::new(opened()));
    s.documents.reader = Some(r);
    apply(&mut s, DocsAction::ToggleDiff(Target::Library));
    apply(&mut s, DocsAction::ToggleSource(Target::Library));
    let r = s.documents.reader.as_ref().unwrap();
    assert!(r.show_source && !r.show_diff);
    apply(&mut s, DocsAction::ToggleDiff(Target::Library));
    let r = s.documents.reader.as_ref().unwrap();
    assert!(r.show_diff && !r.show_source);
}

#[test]
fn history_reorders_pairs_replaces_the_older_side_and_allows_deselecting_either() {
    assert_eq!(review_selection(1, None, 3, true), (3, Some(1)));
    assert_eq!(review_selection(3, Some(1), 2, true), (3, Some(2)));
    assert_eq!(review_selection(3, Some(1), 1, true), (3, None));
    assert_eq!(review_selection(3, Some(1), 3, true), (1, None));
    assert_eq!(review_selection(3, Some(1), 2, false), (2, None));
    assert_eq!(review_selection(3, None, 3, true), (3, None));
}

#[test]
fn comparing_previews_discards_a_late_older_page_without_changing_the_shown_revision() {
    let mut s = setup();
    let mut r = Reader::new(ID.into(), None, None);
    let mut doc = opened();
    r.opened.data = Some(Box::new(doc.clone()));
    r.show_diff = true;
    s.documents.reader = Some(r);
    apply(&mut s, DocsAction::SideBySide(Target::Library));
    let DocsCmd::Open {
        request: first,
        number: Some(2),
        ..
    } = docs_cmds(&mut s)[0]
    else {
        panic!()
    };
    apply(
        &mut s,
        DocsAction::SetDiffFrom {
            target: Target::Library,
            from: 1,
        },
    );
    let DocsCmd::Open {
        request: second,
        number: Some(1),
        ..
    } = docs_cmds(&mut s)[0]
    else {
        panic!()
    };
    for (request, n) in [(second, 1), (first, 2)] {
        doc.content.version.number = n;
        apply_update(
            &mut s,
            DocsUpdate::Opened {
                request,
                id: ID.into(),
                result: Ok(Box::new(doc.clone())),
            },
        );
    }
    let r = s.documents.reader.as_ref().unwrap();
    assert_eq!(r.shown(), Some(3));
    assert_eq!(r.older.data.as_ref().unwrap().content.version.number, 1);
    apply(
        &mut s,
        DocsAction::SetDiffKind {
            target: Target::Library,
            kind: DiffKind::Html,
        },
    );
    let r = s.documents.reader.as_ref().unwrap();
    assert!(!r.side_by_side && r.older.data.is_none());
    assert!(matches!(
        docs_cmds(&mut s)[0],
        DocsCmd::Diff {
            from: 1,
            to: 3,
            kind: DiffKind::Html,
            ..
        }
    ));
}

#[test]
fn sidebar_toggles_out_of_review_and_ignores_stale_counts() {
    let mut s = setup();
    assert_eq!(sidebar_count(&mut s), 0);
    let DocsCmd::Count { request: old } = docs_cmds(&mut s)[0] else {
        panic!()
    };
    assert_eq!(sidebar_count(&mut s), 0);
    assert!(docs_cmds(&mut s).is_empty());
    apply(&mut s, DocsAction::ToggleLibrary);
    let DocsCmd::LoadLibrary { request, .. } = docs_cmds(&mut s)[0] else {
        panic!()
    };
    apply_update(
        &mut s,
        DocsUpdate::Library {
            request,
            result: Ok(Box::new(Library {
                count: 1,
                total: 4,
                ..Default::default()
            })),
        },
    );
    apply_update(
        &mut s,
        DocsUpdate::Count {
            request: old,
            total: Some(12),
        },
    );
    assert_eq!(sidebar_count(&mut s), 4);
    s.documents.reader = Some(Reader::new(ID.into(), None, None));
    apply(&mut s, DocsAction::ToggleLibrary);
    assert_eq!(s.view, View::Workspace);
    assert!(s.documents.reader.is_none());
    apply(&mut s, DocsAction::ToggleLibrary);
    assert_eq!(s.view, View::Documents);
    assert!(s.documents.reader.is_none());
}

#[test]
fn successful_restore_follows_the_latest_only_in_the_initiating_reader() {
    let mut s = setup();
    let mut library = Reader::new(ID.into(), None, Some(1));
    library.opened.request = 41;
    library.show_diff = true;
    let mut pane = Reader::new(ID.into(), Some("ws".into()), Some(2));
    pane.opened.request = 42;
    s.documents.reader = Some(library);
    s.documents.pane = Some(pane);
    apply_update(
        &mut s,
        DocsUpdate::Restored {
            id: ID.into(),
            reader_request: 41,
        },
    );
    let library = s.documents.reader.as_ref().unwrap();
    assert_eq!(library.number, None);
    assert!(!library.show_diff);
    assert_eq!(s.documents.pane.as_ref().unwrap().number, Some(2));
    let commands = docs_cmds(&mut s);
    assert!(matches!(commands[0], DocsCmd::Open { number: None, .. }));
    assert!(matches!(
        commands[1],
        DocsCmd::Open {
            number: Some(2),
            ..
        }
    ));
}
