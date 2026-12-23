//! The SCM reducer: live PR updates, banner actions, auto-archive and
//! CI auto-fix hand-offs, and the Issues / PRs list model.

use super::*;
use crate::backend::PrSummary;
use crate::backend::lifecycle::{LifecycleCmd, LifecycleUpdate, ScriptChoice};
use crate::state::tests_support::{repository, workspace};
use claudette::scm::types::{IssueLabel, IssueState, PrState};

fn setup() -> AppState {
    let mut s = AppState {
        hydrated: true,
        ..AppState::default()
    };
    s.repos.push(repository("r"));
    s.workspaces.push(workspace("ws"));
    s.selected_workspace = Some("ws".into());
    s.view = View::Workspace;
    s
}

fn scm_cmds(s: &mut AppState) -> Vec<ScmCmd> {
    std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Scm(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn summary(state: &str) -> PrSummary {
    PrSummary {
        number: Some(5),
        state: Some(state.into()),
        title: Some("Add it".into()),
        url: Some("https://x/5".into()),
        ..PrSummary::default()
    }
}

#[test]
fn focus_is_sent_once_per_selection_change() {
    let mut s = setup();
    sync(&mut s);
    sync(&mut s);
    let cmds = scm_cmds(&mut s);
    assert!(matches!(
        cmds.as_slice(),
        [ScmCmd::Focus { workspace_id: Some(w) }] if w == "ws"
    ));
    s.view = View::Dashboard;
    sync(&mut s);
    assert!(matches!(
        scm_cmds(&mut s).as_slice(),
        [ScmCmd::Focus { workspace_id: None }]
    ));
}

#[test]
fn detail_updates_and_clears_the_pr_live() {
    let mut s = setup();
    s.scm.refreshing.insert("ws".into());
    apply_update(
        &mut s,
        ScmUpdate::Detail {
            branch: "main".into(),
            workspace_id: "ws".into(),
            pr: Some(summary("open")),
            error: None,
        },
    );
    assert_eq!(s.pr["ws"].number, Some(5));
    assert!(!s.scm.refreshing.contains("ws"));
    apply_update(
        &mut s,
        ScmUpdate::Detail {
            branch: "main".into(),
            workspace_id: "ws".into(),
            pr: None,
            error: Some("gh: auth".into()),
        },
    );
    assert!(!s.pr.contains_key("ws"));
    assert_eq!(s.scm.errors["ws"], "gh: auth");
    // Unknown / archived rows never get a badge back.
    apply_update(
        &mut s,
        ScmUpdate::Detail {
            branch: "main".into(),
            workspace_id: "gone".into(),
            pr: Some(summary("open")),
            error: None,
        },
    );
    assert!(!s.pr.contains_key("gone"));
}

#[test]
fn merge_asks_first_and_only_for_open_prs() {
    let mut s = setup();
    s.pr.insert("ws".into(), summary("draft"));
    apply(&mut s, ScmAction::AskMerge("ws".into()));
    assert!(s.confirm.is_none());
    s.pr.insert("ws".into(), summary("open"));
    apply(&mut s, ScmAction::AskMerge("ws".into()));
    let c = s.confirm.take().expect("confirm");
    assert!(scm_cmds(&mut s).is_empty());
    let crate::state::Action::Scm(a) = c.action else {
        panic!("not an SCM action")
    };
    apply(&mut s, a.clone());
    apply(&mut s, a);
    let cmds = scm_cmds(&mut s);
    assert!(matches!(
        cmds.as_slice(),
        [ScmCmd::MergePr { workspace_id, number: 5 }] if workspace_id == "ws"
    ));
    apply_update(
        &mut s,
        ScmUpdate::PrMerged {
            workspace_id: "ws".into(),
            number: 5,
            result: Ok(()),
        },
    );
    assert!(s.scm.merging.is_empty());
}

#[test]
fn create_pr_form_submits_and_closes_on_success() {
    let mut s = setup();
    s.base_branches.insert("r".into(), "origin/develop".into());
    apply(&mut s, ScmAction::OpenCreate("ws".into()));
    let f = s.scm.create.as_ref().unwrap();
    assert_eq!(f.base, "develop");
    apply(&mut s, ScmAction::SubmitCreate);
    apply(&mut s, ScmAction::SubmitCreate);
    let cmds = scm_cmds(&mut s);
    assert_eq!(cmds.len(), 1);
    assert!(matches!(&cmds[0], ScmCmd::CreatePr { base, .. } if base == "develop"));
    // Cancel is ignored mid-submit.
    apply(&mut s, ScmAction::CloseCreate);
    assert!(s.scm.create.is_some());
    apply_update(
        &mut s,
        ScmUpdate::PrCreated {
            workspace_id: "ws".into(),
            result: Err("no commits".into()),
        },
    );
    let f = s.scm.create.as_ref().unwrap();
    assert_eq!(f.error.as_deref(), Some("no commits"));
    assert!(!f.submitting);
    apply(&mut s, ScmAction::SubmitCreate);
    apply_update(
        &mut s,
        ScmUpdate::PrCreated {
            workspace_id: "ws".into(),
            result: Ok(77),
        },
    );
    assert!(s.scm.create.is_none());
}

#[test]
fn auto_archive_runs_the_sidebar_archive_without_the_script_and_announces_it() {
    let mut s = setup();
    s.pr.insert("ws".into(), summary("merged"));
    apply_update(
        &mut s,
        ScmUpdate::AutoArchive {
            branch: "main".into(),
            workspace_id: "ws".into(),
            pr_number: Some(5),
        },
    );
    // Deselected, archived optimistically (terminals closed), PR badge gone.
    assert_eq!(s.selected_workspace, None);
    assert_eq!(s.workspace("ws").unwrap().status, WorkspaceStatus::Archived);
    assert!(!s.pr.contains_key("ws"));
    let lc: Vec<LifecycleCmd> = std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Lifecycle(l) => Some(l),
            _ => None,
        })
        .collect();
    assert!(matches!(
        lc.as_slice(),
        [LifecycleCmd::Archive {
            script: ScriptChoice::Skip,
            remember_auto_run: false,
            ..
        }]
    ));
    s.toasts = Default::default();
    crate::workspace_ops::apply_update(
        &mut s,
        LifecycleUpdate::Archived {
            workspace_id: "ws".into(),
            result: Ok(false),
        },
    );
    assert!(!s.toasts.is_empty());
    assert!(s.scm.auto_archiving.is_empty());
    // A second report (already archived) does nothing.
    apply_update(
        &mut s,
        ScmUpdate::AutoArchive {
            branch: "main".into(),
            workspace_id: "ws".into(),
            pr_number: Some(5),
        },
    );
    assert!(s.outbox.is_empty());
}

#[test]
fn auto_archive_messages_match_the_react_toasts() {
    assert_eq!(
        auto_archive_message("feat", Some(3), false),
        "Workspace “feat” archived — PR #3 merged"
    );
    assert_eq!(
        auto_archive_message("feat", None, true),
        "Workspace “feat” deleted — PR merged"
    );
}

#[test]
fn ci_auto_fix_and_starter_dispatch_live_turns() {
    let mut s = setup();
    apply_update(
        &mut s,
        ScmUpdate::CiAutoFix {
            branch: "main".into(),
            workspace_id: "ws".into(),
            chat_session_id: "cs".into(),
            prompt: "fix ci".into(),
            model: Some("sonnet".into()),
            backend_id: None,
        },
    );
    assert!(s.live.contains_key("cs"));
    let sent = std::mem::take(&mut s.outbox);
    assert!(sent.iter().any(|c| matches!(c,
        Command::SendMessage { chat_session_id, prompt, options, .. }
            if chat_session_id == "cs" && prompt == "fix ci"
                && options.model.as_deref() == Some("sonnet")
                && options.permission_level == "full" && !options.plan_mode)));

    s.scm.starting.insert("k".into());
    apply_update(
        &mut s,
        ScmUpdate::Starter {
            workspace_id: "ws".into(),
            chat_session_id: "cs2".into(),
            prompt: "Please investigate".into(),
            number: 4,
            key: "k".into(),
        },
    );
    assert!(s.live.contains_key("cs2"));
    assert!(s.scm.starting.is_empty());
}

#[test]
fn start_from_item_is_idempotent_while_in_flight() {
    let mut s = setup();
    let item = StartItem {
        repo_id: "r".into(),
        kind: ItemKind::Issue,
        number: 4,
        title: "t".into(),
        url: "u".into(),
        branch: None,
    };
    apply(&mut s, ScmAction::Start(item.clone()));
    apply(&mut s, ScmAction::Start(item));
    assert_eq!(scm_cmds(&mut s).len(), 1);
}

#[test]
fn opening_the_view_and_switching_tabs_loads_lists() {
    let mut s = setup();
    apply(&mut s, ScmAction::OpenView("r".into()));
    assert_eq!(s.view, View::ScmLists);
    apply(&mut s, ScmAction::SetTab(Tab::Prs));
    apply(&mut s, ScmAction::SetPrScope(PullRequestScope::Mine));
    apply(&mut s, ScmAction::Reload { force: true });
    let kinds: Vec<(ListKind, bool)> = scm_cmds(&mut s)
        .into_iter()
        .filter_map(|c| match c {
            ScmCmd::LoadList { kind, force, .. } => Some((kind, force)),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            (ListKind::Issues(IssueScope::Open), false),
            (ListKind::Prs(PullRequestScope::Open), false),
            (ListKind::Prs(PullRequestScope::Mine), false),
            (ListKind::Prs(PullRequestScope::Mine), true),
        ]
    );
    let kind = ListKind::Prs(PullRequestScope::Mine);
    assert!(s.scm.loading.contains(&("r".to_string(), kind)));
    apply_update(
        &mut s,
        ScmUpdate::List {
            repo_id: "r".into(),
            kind,
            payload: ListPayload::default(),
        },
    );
    assert!(!s.scm.loading.contains(&("r".to_string(), kind)));
}

fn issue(number: u64, title: &str, labels: &[&str]) -> Issue {
    Issue {
        number,
        title: title.into(),
        url: format!("https://x/{number}"),
        state: IssueState::Open,
        author: Some("alice".into()),
        labels: labels
            .iter()
            .map(|l| IssueLabel {
                name: l.to_string(),
                color: String::new(),
            })
            .collect(),
        comment_count: 0,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn search_matches_number_title_author_and_labels() {
    let i = issue(123, "Crash when saving", &["bug", "editor"]);
    assert!(issue_matches(&i, ""));
    assert!(issue_matches(&i, "#12"));
    assert!(!issue_matches(&i, "#9"));
    assert!(issue_matches(&i, "crash sav"));
    assert!(issue_matches(&i, "ALICE"));
    assert!(issue_matches(&i, "editor"));
    assert!(!issue_matches(&i, "crash network"));
    let p = PullRequest {
        number: 8,
        title: "Speed up diff".into(),
        state: PrState::Open,
        url: String::new(),
        author: "bob".into(),
        branch: "perf/diff".into(),
        base: "main".into(),
        draft: false,
        ci_status: None,
        merged_at: None,
        ..Default::default()
    };
    assert!(pr_matches(&p, "perf/"));
    assert!(pr_matches(&p, "bob"));
    assert!(!pr_matches(&p, "alice"));
}

#[test]
fn links_resolve_to_the_newest_live_workspace() {
    let mut s = setup();
    let mut archived = workspace("old");
    archived.status = WorkspaceStatus::Archived;
    s.workspaces.push(archived);
    let link = |ws: &str, at: &str| ReviewLinkView {
        review_run: None,
        link: WorkspaceScmLinkRow {
            workspace_id: ws.into(),
            repo_id: "r".into(),
            kind: "issue".into(),
            number: 4,
            url: String::new(),
            title: String::new(),
            created_at: at.into(),
            purpose: claudette::db::work_purpose(),
            reviewed_sha: None,
            reviewed_at: None,
            review_head_sha: None,
        },
    };
    s.scm.links.insert(
        "r".into(),
        vec![link("ws", "2026-01-01"), link("old", "2026-02-01")],
    );
    assert_eq!(
        linked_workspace(&s, "r", ItemKind::Issue, 4).map(|w| w.id.as_str()),
        Some("ws")
    );
    assert!(linked_workspace(&s, "r", ItemKind::Pr, 4).is_none());
    assert!(workspace_link(&s, &s.workspaces[0]).is_none());
    s.settings
        .insert(crate::backend::scm::PROJECT_VIEW_KEY.into(), "true".into());
    assert_eq!(workspace_link(&s, &s.workspaces[0]).unwrap().number, 4);
    assert!(crate::ui::icons::exists("link"));
}

#[test]
fn time_ago_is_compact() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-20T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert_eq!(time_ago("2026-12-20T11:59:30Z", now), "now");
    assert_eq!(time_ago("2026-12-20T11:30:00Z", now), "30m");
    assert_eq!(time_ago("2026-12-18T12:00:00Z", now), "2d");
    assert_eq!(time_ago("2026-11-29T12:00:00Z", now), "3w");
    assert_eq!(time_ago("bogus", now), "");
}

#[test]
fn project_start_keeps_choice_with_input_dialog_and_first_turn() {
    let mut s = setup();
    s.repos[0].required_inputs =
        Some(serde_json::from_str(r#"[{"type":"string","key":"LAB","label":"Lab"}]"#).unwrap());
    let model = crate::views::chat::model_picker::registry(&[], None)
        .into_iter()
        .find(|m| m.id == "haiku")
        .unwrap();
    let item = StartItem {
        repo_id: "r".into(),
        kind: ItemKind::Pr,
        number: 51,
        title: "Review".into(),
        url: "https://example.invalid/51".into(),
        branch: Some("fix/test".into()),
    };
    let key = item.key();
    let request = Box::new(StartRequest {
        item,
        model: Some(model),
        inputs: None,
    });
    apply(&mut s, ScmAction::StartConfigured(request.clone()));
    assert!(s.scm.starting.is_empty() && scm_cmds(&mut s).is_empty());
    // Cancel before creation, then reopen. The idempotency key is still usable.
    assert_eq!(s.new_workspace.take().unwrap().scm.as_ref(), Some(&request));
    apply(&mut s, ScmAction::StartConfigured(request));
    let mut req = s.new_workspace.take().unwrap().scm.unwrap();
    req.inputs = Some(HashMap::from([("LAB".into(), "QA".into())]));
    apply(&mut s, ScmAction::StartConfigured(req));
    assert!(
        matches!(&scm_cmds(&mut s)[..],[ScmCmd::StartFromItem{input_values:Some(inputs),item}] if inputs["LAB"]=="QA" && item.number==51)
    );
    apply_update(
        &mut s,
        ScmUpdate::Starter {
            workspace_id: "ws".into(),
            chat_session_id: "new".into(),
            prompt: "review".into(),
            number: 51,
            key,
        },
    );
    assert!(s.scm.start_models.is_empty() && s.scm.starting.is_empty());
    assert_eq!(s.settings["model:new"], "haiku");
    assert!(s.outbox.iter().any(|cmd| matches!(cmd, Command::SendMessage{options,chat_session_id,..} if chat_session_id=="new" && options.model.as_deref()==Some("haiku"))));
}

#[test]
fn plain_pr_workspace_uses_repo_base_and_never_sends_a_turn() {
    let mut s = setup();
    apply(
        &mut s,
        ScmAction::NewInRepo {
            repo_id: "r".into(),
            head: "fix/example".into(),
        },
    );
    assert!(
        matches!(&s.actions[..],[crate::state::Action::CreateWorkspace{repo_id,name,..}] if repo_id=="r" && name.is_empty())
    );
    assert_eq!(
        s.new_workspace.as_ref().unwrap().pr_head.as_deref(),
        Some("fix/example")
    );
    s.apply_event(crate::backend::Event::WorkspaceSubmitted(Ok(())));
    assert!(s.new_workspace.is_none() && s.scm.starting.is_empty());
    assert!(!s.outbox.iter().any(|cmd| matches!(
        cmd,
        Command::SendMessage { .. } | Command::Scm(ScmCmd::StartFromItem { .. })
    )));
}

#[test]
fn archived_selection_releases_focus_until_restored() {
    let mut s = setup();
    sync(&mut s);
    scm_cmds(&mut s);
    s.workspaces[0].status = WorkspaceStatus::Archived;
    sync(&mut s);
    assert!(matches!(
        scm_cmds(&mut s).as_slice(),
        [ScmCmd::Focus { workspace_id: None }]
    ));
    s.workspaces[0].status = WorkspaceStatus::Active;
    sync(&mut s);
    assert!(
        matches!(scm_cmds(&mut s).as_slice(), [ScmCmd::Focus { workspace_id: Some(w) }] if w == "ws")
    );
}

#[test]
fn changed_branch_drops_the_prior_badge_and_refreshes_changes_once() {
    let mut s = setup();
    s.pr.insert("ws".into(), summary("open"));
    s.scm.errors.insert("ws".into(), "old".into());
    let renamed = crate::backend::Event::BranchResolved {
        workspace_id: "ws".into(),
        branch: "qa/spring".into(),
    };
    s.apply_event(renamed.clone());
    assert_eq!(s.workspaces[0].branch_name, "qa/spring");
    assert!(!s.pr.contains_key("ws") && !s.scm.errors.contains_key("ws"));
    s.pr.insert("ws".into(), summary("open"));
    s.apply_event(renamed);
    assert!(s.pr.contains_key("ws"));
    assert_eq!(
        s.outbox
            .iter()
            .filter(|c| matches!(c, Command::LoadChanges { .. }))
            .count(),
        1
    );
    s.workspaces[0].status = WorkspaceStatus::Archived;
    s.apply_event(crate::backend::Event::BranchResolved {
        workspace_id: "ws".into(),
        branch: "late".into(),
    });
    assert_eq!(s.workspaces[0].branch_name, "qa/spring");
}

#[test]
fn a_delayed_pr_response_cannot_badge_archive_or_start_a_turn_on_another_branch() {
    let mut s = setup();
    for update in [
        ScmUpdate::Detail {
            workspace_id: "ws".into(),
            branch: "old".into(),
            pr: Some(summary("merged")),
            error: None,
        },
        ScmUpdate::AutoArchive {
            workspace_id: "ws".into(),
            branch: "old".into(),
            pr_number: Some(5),
        },
        ScmUpdate::CiAutoFix {
            workspace_id: "ws".into(),
            branch: "old".into(),
            chat_session_id: "cs".into(),
            prompt: "fix".into(),
            model: None,
            backend_id: None,
        },
    ] {
        apply_update(&mut s, update);
    }
    assert!(s.pr.is_empty());
    assert_eq!(s.workspaces[0].status, WorkspaceStatus::Active);
    assert!(s.outbox.is_empty());
}

#[test]
fn write_error_keeps_the_cli_diagnostic_without_the_lua_trace() {
    let raw = "Plugin script error: runtime error: [string \"plugins/github/init.lua\"]:8: gh failed: push the branch\nthen retry\n\nstack traceback:\nfoo";
    assert_eq!(pr_write_error(raw.into()), "push the branch\nthen retry");
    assert_eq!(
        pr_write_error("provider unavailable".into()),
        "provider unavailable"
    );
}
