//! Review actions shared by the Changes tab, the diff viewer and the
//! checkpoint pane: open a (layer or checkpoint) diff, stage / unstage /
//! discard a file, list / preview / restore checkpoints, and the refreshes
//! that follow each.

use claudette::model::ConversationCheckpoint;
use claudette::model::diff::DiffFile;

use crate::backend::{Command, DiffSource, GitOp, Layer, ToastKind};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState, CheckpointPane, Pane};
use crate::ui::modal::Confirm;
use crate::views::diff_viewer::DiffPane;

fn worktree(s: &AppState, ws: &str) -> Option<String> {
    s.workspace(ws).and_then(|w| w.worktree_path.clone())
}

fn next_request(s: &mut AppState) -> u64 {
    s.next_request += 1;
    s.next_request
}

/// Send the loads for a diff pane (the diff, plus the new side's full
/// text when it's the worktree, so hidden context can expand).
fn request_diff(s: &mut AppState, ws: &str, pane: &DiffPane) {
    let Some(worktree) = worktree(s, ws) else {
        return;
    };
    let merge_base = s
        .changes
        .get(ws)
        .and_then(|c| c.merge_base.clone())
        .unwrap_or_default();
    s.send(Command::LoadFileDiff {
        workspace_id: ws.to_string(),
        worktree: worktree.clone(),
        merge_base,
        path: pane.path.clone(),
        request: pane.request,
        source: pane.source.clone(),
    });
    if pane.expandable() {
        s.send(Command::LoadDiffContext {
            workspace_id: ws.to_string(),
            worktree,
            path: pane.path.clone(),
            request: pane.request,
        });
    }
}

pub fn open_diff(s: &mut AppState, ws: &str, file: DiffFile, layer: Option<Layer>) {
    if layer == Some(Layer::Committed)
        && let Some(c) = s.changes.get_mut(ws)
    {
        c.commit_tabs.remove(&file.path);
    }
    open_source(s, ws, file, layer, DiffSource::Worktree { layer });
}

pub fn open_commit(s: &mut AppState, ws: &str, file: DiffFile, hash: String) {
    let Some(changes) = s.changes.get_mut(ws) else {
        return;
    };
    changes
        .commit_tabs
        .insert(file.path.clone(), (hash.clone(), file.clone()));
    open_source(
        s,
        ws,
        file,
        Some(Layer::Committed),
        DiffSource::Commit { hash },
    );
}

fn open_source(
    s: &mut AppState,
    ws: &str,
    file: DiffFile,
    layer: Option<Layer>,
    source: DiffSource,
) {
    let path = file.path.clone();
    let Some(pane) = ask_diff(s, ws, file, source.clone()) else {
        return;
    };
    let request = pane.request;
    crate::workspace_tabs::open_diff(s, ws, &path, layer);
    s.panes.insert(ws.to_string(), Pane::Diff(Box::new(pane)));
    crate::diff_ahead::open(s, ws, &path, &source, request);
}

/// Ask for a diff. None if the workspace has nothing to compare.
pub fn ask_diff(
    s: &mut AppState,
    ws: &str,
    file: DiffFile,
    source: DiffSource,
) -> Option<DiffPane> {
    let has_base = s.changes.get(ws).is_some_and(|c| c.merge_base.is_some());
    if worktree(s, ws).is_none() || !has_base {
        return None;
    }
    let pane = DiffPane::new(next_request(s), file, source);
    request_diff(s, ws, &pane);
    Some(pane)
}

/// Follow external git add / restore --staged without changing which
/// half of a partially staged file the user is reviewing.
pub fn sync_diff_layer(s: &mut AppState, ws: &str) {
    let Some(Pane::Diff(d)) = s.panes.get(ws) else {
        return;
    };
    let DiffSource::Worktree {
        layer: Some(current),
    } = d.source
    else {
        return;
    };
    if current == Layer::Committed {
        return;
    }
    let Some(groups) = s.changes.get(ws).and_then(|c| c.staged.as_ref()) else {
        return;
    };
    let layers = [
        (Layer::Staged, &groups.staged),
        (Layer::Unstaged, &groups.unstaged),
        (Layer::Untracked, &groups.untracked),
    ];
    let mut moved = None;
    for (layer, files) in layers {
        if let Some(file) = files.iter().find(|f| f.path == d.path) {
            if layer == current {
                return;
            }
            moved = Some((layer, file));
        }
    }
    if let Some((layer, file)) = moved {
        let file = file.clone();
        crate::workspace_tabs::move_diff(s, ws, Some(layer));
        open_diff(s, ws, file, Some(layer));
    }
}

/// Re-request whatever diff the workspace's pane shows (after a git op).
pub fn reload_diff(s: &mut AppState, ws: &str) {
    let Some(Pane::Diff(d)) = s.panes.get(ws) else {
        return;
    };
    let mut pane = (**d).clone();
    pane.request = next_request(s);
    pane.reset();
    request_diff(s, ws, &pane);
    s.panes.insert(ws.to_string(), Pane::Diff(Box::new(pane)));
}

pub fn git_file_op(s: &mut AppState, ws: &str, path: &str, op: GitOp, confirmed: bool) {
    if let GitOp::Discard { untracked } = op
        && !confirmed
    {
        // Discard-confirmation copy.
        let (title, verb, body) = if untracked {
            (
                "discard_title_untracked",
                "discard_action_delete",
                "discard_desc_untracked",
            )
        } else {
            (
                "discard_title_unstaged",
                "discard_action_discard",
                "discard_desc_unstaged",
            )
        };
        let (title, verb) = (tr("common", title), tr("common", verb));
        let body = plain(tr("common", body), path);
        s.confirm = Some(Confirm {
            title: title.into(),
            body,
            confirm: verb.into(),
            danger: true,
            action: Action::GitFileOp {
                workspace_id: ws.to_string(),
                path: path.to_string(),
                op,
                confirmed: true,
            },
        });
        return;
    }
    send_git(s, ws, vec![path.to_string()], op);
}

/// A locale string written for React's `<Trans>`, as plain text.
fn plain(text: &str, target: &str) -> String {
    text.replace("<target/>", target)
        .replace("<strong>", "")
        .replace("</strong>", "")
}

/// Act on the group as it was when clicked. Never widen a confirmation to
/// include newer changes, or allow a bulk deletion of untracked files.
pub fn git_group_op(s: &mut AppState, ws: &str, paths: Vec<String>, op: GitOp, confirmed: bool) {
    let Some(changes) = s
        .changes
        .get(ws)
        .filter(|c| !c.git_busy && !paths.is_empty())
    else {
        return;
    };
    let Some(groups) = changes.staged.as_ref() else {
        return;
    };
    let files = match op {
        GitOp::Stage | GitOp::Discard { untracked: false } => &groups.unstaged,
        GitOp::Unstage => &groups.staged,
        GitOp::Discard { untracked: true } => return,
    };
    if !files.iter().map(|f| &f.path).eq(paths.iter()) {
        s.toasts.push(
            ToastKind::Info,
            "Changes updated. Review the group and try again.",
        );
        return;
    }
    if matches!(op, GitOp::Discard { .. }) && !confirmed {
        let count = paths.len();
        let files = tf("common", "discard_files", &[("count", &count)]);
        s.confirm = Some(Confirm {
            title: tr("common", "discard_title_bulk_unstaged").into(),
            body: plain(tr("common", "discard_desc_bulk_unstaged"), &files),
            confirm: tr("common", "discard_action_discard").into(),
            danger: true,
            action: Action::GitGroup {
                workspace_id: ws.into(),
                paths,
                op,
                confirmed: true,
            },
        });
        return;
    }
    send_git(s, ws, paths, op);
}

fn send_git(s: &mut AppState, ws: &str, paths: Vec<String>, op: GitOp) {
    let Some(worktree) = worktree(s, ws) else {
        return;
    };
    let changes = s.changes.entry(ws.to_string()).or_default();
    if changes.git_busy {
        return;
    }
    changes.git_busy = true;
    s.send(Command::GitFileOp {
        workspace_id: ws.to_string(),
        worktree,
        paths,
        op,
    });
}

pub fn on_git_op_done(s: &mut AppState, ws: &str, paths: &[String], op: GitOp, ok: bool) {
    if let Some(c) = s.changes.get_mut(ws) {
        c.git_busy = false;
    }
    s.refresh_changes(ws);
    if ok {
        if let Some(tree) = worktree(s, ws) {
            crate::workspace_refresh::request_files(s, ws, tree);
        }
        if matches!(op, GitOp::Discard { .. }) {
            crate::editor::reload_clean(s, ws);
            let msg = match (op, paths) {
                (GitOp::Discard { untracked: true }, [path]) => format!("Deleted {path}"),
                (_, [path]) => format!("Discarded changes to {path}"),
                _ => format!("Discarded changes to {} files", paths.len()),
            };
            s.toasts.push(ToastKind::Success, msg);
        }
        if matches!(s.panes.get(ws), Some(Pane::Diff(d)) if paths.contains(&d.path) && matches!(d.source,DiffSource::Worktree { .. }))
        {
            // A staged file moves layers: follow it into the new one.
            if let Some(Pane::Diff(d)) = s.panes.get(ws)
                && let DiffSource::Worktree { layer: Some(l) } = d.source
            {
                let next = match (op, l) {
                    (GitOp::Stage, Layer::Unstaged | Layer::Untracked) => Layer::Staged,
                    (GitOp::Unstage, Layer::Staged)
                        if matches!(d.file.status, claudette::model::diff::FileStatus::Added) =>
                    {
                        Layer::Untracked
                    }
                    (GitOp::Unstage, Layer::Staged) => Layer::Unstaged,
                    (_, l) => l,
                };
                crate::workspace_tabs::move_diff(s, ws, Some(next));
            }
            reload_diff(s, ws);
        }
    }
}

/// The Changes tab's checkpoints, scoped to the active chat session.
pub fn load_checkpoints(s: &mut AppState, ws: &str) {
    let chat_session_id = s.active_session_id(ws).map(str::to_string);
    s.send(Command::LoadCheckpoints {
        workspace_id: ws.to_string(),
        chat_session_id,
    });
}

/// The loaded checkpoint list belongs to another session than the active
/// one (the user switched tabs): load it again.
pub fn checkpoints_stale(s: &AppState, ws: &str) -> bool {
    let active = s.active_session_id(ws);
    s.changes.get(ws).is_some_and(|c| {
        c.checkpoints_open && c.checkpoints.is_some() && c.checkpoints_scope.as_deref() != active
    })
}

/// The session "Restore files & chat" rolls back: the checkpoint's own,
/// or the active one for a legacy checkpoint taken before sessions.
pub fn rollback_session(s: &AppState, ws: &str, cp: &CheckpointPane) -> Option<String> {
    if cp.chat_session_id.is_empty() {
        s.active_session_id(ws).map(str::to_string)
    } else {
        Some(cp.chat_session_id.clone())
    }
}

pub fn open_checkpoint(s: &mut AppState, ws: &str, cp: ConversationCheckpoint) {
    let Some(worktree) = worktree(s, ws) else {
        return;
    };
    s.send(Command::LoadCheckpointSummary {
        workspace_id: ws.to_string(),
        worktree,
        checkpoint_id: cp.id.clone(),
    });
    s.panes.insert(
        ws.to_string(),
        Pane::Checkpoint(Box::new(CheckpointPane {
            id: cp.id,
            chat_session_id: cp.chat_session_id,
            turn: cp.turn_index,
            created_at: cp.created_at,
            summary: None,
        })),
    );
}

pub fn open_checkpoint_diff(s: &mut AppState, ws: &str, id: &str, turn: i32, file: DiffFile) {
    let request = next_request(s);
    let pane = DiffPane::new(
        request,
        file,
        DiffSource::Checkpoint {
            id: id.to_string(),
            turn,
        },
    );
    request_diff(s, ws, &pane);
    s.panes.insert(ws.to_string(), Pane::Diff(Box::new(pane)));
}

/// The confirmation for a restore (files only, or files and chat).
pub fn restore_confirm_text(turn: i32, with_chat: bool) -> (&'static str, String, &'static str) {
    let turn = turn + 1;
    if with_chat {
        (
            "Restore files and chat to this checkpoint?",
            format!(
                "Every file in the workspace goes back to how it was after turn {turn}, and the \
                 conversation after that turn is deleted. The agent starts a fresh session that \
                 remembers the turns that remain. Changes made since then are lost, including \
                 uncommitted edits. This cannot be undone."
            ),
            "Restore files & chat",
        )
    } else {
        (
            "Restore files to this checkpoint?",
            format!(
                "Every file in the workspace goes back to how it was after turn {turn}. Changes \
                 made since then are lost, including uncommitted edits. The conversation is \
                 kept. This cannot be undone."
            ),
            "Restore files",
        )
    }
}

pub fn restore_checkpoint(
    s: &mut AppState,
    ws: &str,
    id: &str,
    turn: i32,
    chat_session_id: Option<String>,
    confirmed: bool,
) {
    if s.live.values().any(|l| l.workspace_id == ws) {
        s.toasts.push(
            ToastKind::Info,
            "Stop the running agent before restoring a checkpoint.",
        );
        return;
    }
    if !confirmed {
        let (title, body, confirm) = restore_confirm_text(turn, chat_session_id.is_some());
        s.confirm = Some(Confirm {
            title: title.into(),
            body,
            confirm: confirm.into(),
            danger: true,
            action: Action::RestoreCheckpoint {
                workspace_id: ws.to_string(),
                checkpoint_id: id.to_string(),
                turn,
                chat_session_id,
                confirmed: true,
            },
        });
        return;
    }
    let Some(worktree) = worktree(s, ws) else {
        return;
    };
    s.send(Command::RestoreCheckpoint {
        workspace_id: ws.to_string(),
        worktree,
        checkpoint_id: id.to_string(),
        chat_session_id,
    });
}

pub fn on_restored(
    s: &mut AppState,
    ws: &str,
    checkpoint_id: &str,
    chat_session_id: Option<&str>,
    ok: bool,
) {
    if !ok {
        return;
    }
    if let Some(cs) = chat_session_id {
        // The later messages, checkpoints and subagent runs are gone:
        // reload the transcript from the DB, and the pruned list.
        s.transcripts.remove(cs);
        s.agents.cards.remove(cs);
        s.failed_turns.remove(cs);
        s.ensure_transcript(cs);
        if s.changes.get(ws).is_some_and(|c| c.checkpoints_open) {
            load_checkpoints(s, ws);
        }
    }
    s.refresh_changes(ws);
    crate::editor::reload_clean(s, ws);
    // The worktree now matches the checkpoint: refresh an open summary.
    if let Some(Pane::Checkpoint(c)) = s.panes.get_mut(ws)
        && c.id == checkpoint_id
    {
        c.summary = None;
        if let Some(worktree) = s.workspace(ws).and_then(|w| w.worktree_path.clone()) {
            s.outbox.push(Command::LoadCheckpointSummary {
                workspace_id: ws.to_string(),
                worktree,
                checkpoint_id: checkpoint_id.to_string(),
            });
        }
    }
    s.file_lists.remove(ws);
    s.ensure_workspace_loaded(ws);
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::diff::FileStatus;

    fn file(p: &str) -> DiffFile {
        DiffFile {
            path: p.into(),
            status: FileStatus::Modified,
            additions: Some(1),
            deletions: Some(0),
        }
    }

    #[test]
    fn discard_group_rechecks_the_snapshot_and_never_deletes_untracked_files() {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        s.changes.entry("w".into()).or_default().staged =
            Some(claudette::model::diff::StagedDiffFiles {
                unstaged: vec![file("a"), file("b")],
                untracked: vec![file("c")],
                ..Default::default()
            });
        let files = vec!["a".to_string(), "b".to_string()];
        let discard = GitOp::Discard { untracked: false };
        git_group_op(&mut s, "w", files.clone(), discard, false);
        assert!(s.outbox.is_empty());
        let modal = s.confirm.take().unwrap();
        assert_eq!(modal.title, "Discard all unstaged changes?");
        assert!(modal.body.contains("across 2 files"));
        let Action::GitGroup {
            paths,
            op,
            confirmed,
            ..
        } = modal.action
        else {
            panic!()
        };
        assert!(confirmed);
        s.changes
            .get_mut("w")
            .unwrap()
            .staged
            .as_mut()
            .unwrap()
            .unstaged
            .push(file("newer"));
        git_group_op(&mut s, "w", paths, op, confirmed);
        git_group_op(
            &mut s,
            "w",
            vec!["c".into()],
            GitOp::Discard { untracked: true },
            true,
        );
        assert!(s.outbox.is_empty());
        s.changes
            .get_mut("w")
            .unwrap()
            .staged
            .as_mut()
            .unwrap()
            .unstaged
            .pop();
        git_group_op(&mut s, "w", files.clone(), discard, true);
        git_group_op(&mut s, "w", files.clone(), GitOp::Stage, true);
        assert!(
            matches!(s.outbox.as_slice(),[Command::GitFileOp {paths,op,..}] if paths==&files && *op==discard)
        );
        assert!(s.changes["w"].git_busy);
        on_git_op_done(&mut s, "w", &files, discard, false);
        assert!(!s.changes["w"].git_busy);
    }

    #[test]
    fn pinned_patch_survives_tab_switches_and_index_changes_until_closed_or_replaced() {
        use crate::workspace_tabs::{self, Tab};
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        s.changes.entry("w".into()).or_default().merge_base = Some("base".into());
        open_commit(&mut s, "w", file("notes.md"), "abc1234".into());
        let tab = workspace_tabs::current_diff(&s, "w").unwrap();
        assert_eq!(tab.layer, Some(Layer::Committed));
        assert!(!serde_json::to_string(&tab).unwrap().contains("abc1234"));
        assert!(s.outbox.iter().any(|c|matches!(c,Command::LoadFileDiff {source:DiffSource::Commit {hash},..} if hash=="abc1234")));
        assert!(
            !s.outbox
                .iter()
                .any(|c| matches!(c, Command::LoadDiffContext { .. }))
        );
        let before = s.next_request;
        on_git_op_done(
            &mut s,
            "w",
            &["x".into(), "notes.md".into()],
            GitOp::Stage,
            true,
        );
        assert_eq!(before, s.next_request);
        s.panes.insert("w".into(), Pane::Chat);
        Tab::Diff(tab.clone()).select(&mut s, "w");
        assert!(matches!(s.actions.last(), Some(Action::OpenCommit {hash,..}) if hash=="abc1234"));
        open_diff(&mut s, "w", file("notes.md"), Some(Layer::Committed));
        assert!(s.changes["w"].commit_tabs.is_empty());
        open_commit(&mut s, "w", file("notes.md"), "aabbcc1".into());
        workspace_tabs::close_diff(&mut s, "w", &tab);
        assert!(s.changes["w"].commit_tabs.is_empty());
    }

    #[test]
    fn discard_asks_before_touching_git() {
        let mut s = AppState::default();
        git_file_op(
            &mut s,
            "w",
            "a.rs",
            GitOp::Discard { untracked: false },
            false,
        );
        assert!(s.outbox.is_empty());
        let c = s.confirm.as_ref().expect("a confirmation");
        assert_eq!(c.title, "Discard changes?");
        assert_eq!(
            c.body,
            "Discard unstaged changes to a.rs. The file will be restored from the index. \
             Any staged changes are kept. This cannot be undone."
        );
        assert!(matches!(
            c.action,
            Action::GitFileOp {
                confirmed: true,
                ..
            }
        ));
        git_file_op(
            &mut s,
            "w",
            "n.rs",
            GitOp::Discard { untracked: true },
            false,
        );
        assert_eq!(s.confirm.as_ref().unwrap().confirm, "Delete");
    }

    #[test]
    fn restore_refuses_while_an_agent_runs_and_confirms_otherwise() {
        let mut s = AppState::default();
        s.live
            .insert("c".into(), crate::state::LiveTurn::new("w".into()));
        restore_checkpoint(&mut s, "w", "cp", 2, None, false);
        assert!(s.confirm.is_none());
        s.live.clear();
        restore_checkpoint(&mut s, "w", "cp", 2, None, false);
        let c = s.confirm.as_ref().unwrap();
        assert!(c.body.contains("after turn 3. Changes made since"));
        assert!(!c.body.contains('\\'));
        assert!(s.outbox.is_empty(), "nothing restores before confirmation");
    }

    #[test]
    fn restore_with_chat_confirms_then_sends_the_session() {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        restore_checkpoint(&mut s, "w", "cp", 0, Some("cs".into()), false);
        let c = s.confirm.clone().unwrap();
        assert_eq!(c.confirm, "Restore files & chat");
        assert!(c.body.contains("conversation after that turn is deleted"));
        assert!(!c.body.contains('\\'));
        let Action::RestoreCheckpoint {
            chat_session_id,
            confirmed: true,
            ..
        } = c.action
        else {
            panic!("confirm re-dispatches the restore");
        };
        restore_checkpoint(&mut s, "w", "cp", 0, chat_session_id, true);
        assert!(matches!(
            s.outbox.as_slice(),
            [Command::RestoreCheckpoint { chat_session_id: Some(cs), .. }] if cs == "cs"
        ));
    }

    #[test]
    fn rollback_session_uses_the_checkpoints_own_or_the_active_one() {
        let mut s = AppState::default();
        s.active_session.insert("w".into(), "active".into());
        let mut cp = CheckpointPane {
            id: "cp".into(),
            chat_session_id: "own".into(),
            turn: 0,
            created_at: String::new(),
            summary: None,
        };
        assert_eq!(rollback_session(&s, "w", &cp).as_deref(), Some("own"));
        cp.chat_session_id.clear();
        assert_eq!(rollback_session(&s, "w", &cp).as_deref(), Some("active"));
    }

    #[test]
    fn checkpoint_list_reloads_after_a_session_switch() {
        let mut s = AppState::default();
        s.active_session.insert("w".into(), "a".into());
        load_checkpoints(&mut s, "w");
        assert!(matches!(
            s.outbox.as_slice(),
            [Command::LoadCheckpoints { chat_session_id: Some(cs), .. }] if cs == "a"
        ));
        let c = s.changes.entry("w".into()).or_default();
        c.checkpoints_open = true;
        c.checkpoints = Some(Ok(Vec::new()));
        c.checkpoints_scope = Some("a".into());
        assert!(!checkpoints_stale(&s, "w"));
        s.active_session.insert("w".into(), "b".into());
        assert!(checkpoints_stale(&s, "w"));
    }

    #[test]
    fn chat_rollback_reloads_the_transcript() {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        s.transcripts.entry("cs".into()).or_default().loaded = true;
        s.failed_turns.insert("cs".into(), "boom".into());
        on_restored(&mut s, "w", "cp", Some("cs"), true);
        assert!(s.failed_turns.is_empty());
        assert!(s.outbox.iter().any(
            |c| matches!(c, Command::LoadMessages { chat_session_id, .. } if chat_session_id == "cs")
        ));
    }

    #[test]
    fn unstage_new_file_and_external_restage_keep_the_open_diff() {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        s.changes.entry("w".into()).or_default().merge_base = Some("base".into());
        let mut added = file("new.txt");
        added.status = FileStatus::Added;
        open_diff(&mut s, "w", added.clone(), Some(Layer::Staged));
        on_git_op_done(&mut s, "w", &["new.txt".into()], GitOp::Unstage, true);
        let source = |s: &AppState| match s.panes.get("w") {
            Some(Pane::Diff(d)) => d.source.clone(),
            _ => panic!("diff closed"),
        };
        assert_eq!(
            source(&s),
            DiffSource::Worktree {
                layer: Some(Layer::Untracked)
            }
        );
        let groups = claudette::model::diff::StagedDiffFiles {
            staged: vec![added],
            ..Default::default()
        };
        s.changes.get_mut("w").unwrap().staged = Some(groups);
        sync_diff_layer(&mut s, "w");
        assert_eq!(
            source(&s),
            DiffSource::Worktree {
                layer: Some(Layer::Staged)
            }
        );
        open_diff(&mut s, "w", file("new.txt"), Some(Layer::Unstaged));
        s.changes
            .get_mut("w")
            .unwrap()
            .staged
            .as_mut()
            .unwrap()
            .unstaged
            .push(file("new.txt"));
        let before = s.next_request;
        sync_diff_layer(&mut s, "w");
        assert_eq!(
            before, s.next_request,
            "partially staged file keeps its layer"
        );
    }

    #[test]
    fn moving_a_diff_keeps_one_staged_tab_and_never_closes_the_file() {
        use crate::workspace_tabs::{self, Tab};
        let mut s = AppState::default();
        s.open_file_tab("w", "a.rs");
        for layer in [Layer::Staged, Layer::Unstaged] {
            workspace_tabs::open_diff(&mut s, "w", "a.rs", Some(layer));
        }
        let mut order: Vec<_> = s.tabs["w"].diffs.iter().cloned().map(Tab::Diff).collect();
        order.insert(
            1,
            Tab::File {
                path: "a.rs".into(),
            },
        );
        workspace_tabs::reorder(&mut s, "w", order);
        s.panes.insert(
            "w".into(),
            Pane::Diff(Box::new(DiffPane::new(
                1,
                file("a.rs"),
                DiffSource::Worktree {
                    layer: Some(Layer::Unstaged),
                },
            ))),
        );
        on_git_op_done(&mut s, "w", &["a.rs".into()], GitOp::Stage, true);
        assert_eq!(s.tabs["w"].diffs.len(), 1);
        assert_eq!(s.tabs["w"].order.len(), 2);
        let diff = workspace_tabs::current_diff(&s, "w").unwrap();
        assert_eq!(diff.layer, Some(Layer::Staged));
        workspace_tabs::close_diff(&mut s, "w", &diff);
        assert!(s.tabs["w"].diffs.is_empty());
        assert_eq!(s.file_tabs["w"], ["a.rs"]);
    }

    #[test]
    fn stage_follows_the_file_into_the_staged_layer() {
        let mut s = AppState::default();
        let pane = DiffPane::new(
            1,
            file("a.rs"),
            DiffSource::Worktree {
                layer: Some(Layer::Unstaged),
            },
        );
        s.panes.insert("w".into(), Pane::Diff(Box::new(pane)));
        on_git_op_done(&mut s, "w", &["a.rs".into()], GitOp::Stage, true);
        match s.panes.get("w") {
            Some(Pane::Diff(d)) => assert_eq!(
                d.source,
                DiffSource::Worktree {
                    layer: Some(Layer::Staged)
                }
            ),
            _ => panic!("diff pane kept"),
        }
        assert!(
            s.outbox
                .iter()
                .any(|c| matches!(c, Command::LoadChanges { .. }))
        );
    }
}
