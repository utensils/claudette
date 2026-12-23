//! Tests for `storage`.

use super::*;

#[test]
fn orphan_delete_is_staged_for_confirmation_first() {
    let mut s = AppState::default();
    confirm_purge(&mut s, vec!["/w/a/x".into()]);
    let staged = |s: &AppState| s.settings_ui.workspace.storage.confirm.clone();
    assert_eq!(staged(&s), Some(vec!["/w/a/x".to_string()]));
    confirm_purge(&mut s, vec!["/a".into(), "/b".into()]);
    assert_eq!(staged(&s).map(|p| p.len()), Some(2));
    assert!(s.outbox.is_empty(), "nothing is deleted before confirming");
}

#[test]
fn purge_state_tracks_progress_and_summarises_failures() {
    let mut s = AppState::default();
    start_purge(&mut s, vec!["/a".into(), "/b".into()]);
    assert_eq!(s.outbox.len(), 1);
    assert_eq!(s.settings_ui.workspace.storage.progress, Some((0, 2)));
    // A second start while one runs is ignored.
    start_purge(&mut s, vec!["/c".into()]);
    assert_eq!(s.outbox.len(), 1);
    s.settings_ui.workspace.storage.orphans = Some(vec![OrphanedWorktree {
        path: "/a".into(),
        size_bytes: 1,
        inferred_repo_slug: "x".into(),
        inferred_repo_name: None,
    }]);
    apply_update(&mut s, Update::OrphanPurged("/a".into()));
    assert!(
        s.settings_ui
            .workspace
            .storage
            .orphans
            .as_ref()
            .unwrap()
            .is_empty()
    );
    apply_update(
        &mut s,
        Update::PurgeDone {
            failures: vec![("/b".into(), "denied".into())],
            skipped: 0,
            total: 2,
        },
    );
    let g = &s.settings_ui.workspace.storage;
    assert!(g.progress.is_none() && g.purging.is_empty());
    assert_eq!(
        g.error.as_deref(),
        Some("1/2 delete(s) failed:\n/b: denied")
    );
}

#[test]
fn a_clean_batch_closes_the_card_and_a_partial_one_keeps_it() {
    let mut s = AppState::default();
    let done = |failures| Update::PurgeDone {
        failures,
        skipped: 0,
        total: 1,
    };
    for (failures, stays) in [(vec![], false), (vec![("/a".into(), "no".into())], true)] {
        confirm_purge(&mut s, vec!["/a".into()]);
        start_purge(&mut s, vec!["/a".into()]);
        apply_update(&mut s, done(failures));
        assert_eq!(s.settings_ui.workspace.storage.confirm.is_some(), stays);
    }
}

#[test]
fn retention_is_busy_until_the_write_is_acknowledged() {
    let mut s = AppState::default();
    save_retention(&mut s, "5000");
    assert!(s.settings_ui.workspace.storage.retention_saving);
    assert!(!s.settings.contains_key(RETENTION_KEY));
    save_retention(&mut s, "7");
    assert_eq!(s.outbox.len(), 1, "one write at a time");
    apply_update(&mut s, Update::RetentionSaved(Err("disk full".into())));
    let g = &s.settings_ui.workspace.storage;
    assert!(!g.retention_saving);
    assert_eq!(g.retention_error.as_deref(), Some("disk full"));
    assert!(!s.settings.contains_key(RETENTION_KEY));
    save_retention(&mut s, "5000");
    apply_update(&mut s, Update::RetentionSaved(Ok("1000".into())));
    assert_eq!(s.settings[RETENTION_KEY], "1000");
    assert!(s.settings_ui.workspace.storage.retention_error.is_none());
}
