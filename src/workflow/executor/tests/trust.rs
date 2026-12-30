//! Repository bots and the trust of their workspace.

use super::*;
use crate::bots::{BotRefusal, WorkspaceTrust, trust::of_workspace};
use crate::code_trust;
use crate::model::CodeTrust;

const NOT_TRUSTED: &str = reason::WORKSPACE_NOT_TRUSTED;

/// How a workspace stops being trusted.
const WAYS: [fn(&Fixture); 4] = [
    // Both, as `ops::code_trust` does it.
    |f| {
        set_row(f, CodeTrust::Untrusted);
        code_trust::write_marker(&f.repo()).unwrap();
    },
    // Only the database.
    |f| set_row(f, CodeTrust::Untrusted),
    // Only the marker.
    |f| code_trust::write_marker(&f.repo()).unwrap(),
    // The worktree is gone, and with it the place of the marker.
    |f| std::fs::rename(f.repo().join(".git"), f.dir.path().join("moved")).unwrap(),
];

fn set_row(f: &Fixture, trust: CodeTrust) {
    f.db().set_workspace_code_trust("w1", trust).unwrap();
}

impl Fixture {
    /// In a trusted workspace, with the repository's bots `looker`, which
    /// reads, and `fixer`, which edits files. Both are approved.
    fn with_repository_bots() -> Self {
        let f = Self::with_unapproved_bots();
        approve(&f.db(), "r1", "looker", BotPermission::Readonly);
        approve(&f.db(), "r1", "fixer", BotPermission::Standard);
        f
    }

    fn with_unapproved_bots() -> Self {
        let f = Self::new();
        std::fs::create_dir(f.repo().join(".git")).unwrap();
        let command = f.command();
        std::fs::create_dir_all(command.parent().unwrap()).unwrap();
        std::fs::write(&command, "Look closely.").unwrap();
        let config = json!({"bots": [
            {"handle": "looker", "name": "Looker", "purpose": "Looks.",
             "instructions": {"command": "look"}, "answer_format": "text"},
            {"handle": "fixer", "name": "Fixer", "purpose": "Fixes.", "permission": "standard",
             "instructions": {"inline": "Fix it."}, "answer_format": "text"},
        ]});
        std::fs::write(f.repo().join(".claudette.json"), config.to_string()).unwrap();
        f
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn command(&self) -> PathBuf {
        self.repo().join(".claude/commands/look.md")
    }

    fn trust(&self) -> WorkspaceTrust {
        of_workspace(&self.db(), "w1")
    }

    /// The bot failed for want of trust, and holds nobody up.
    async fn assert_not_trusted(&self, run: &str) {
        let agent = self.agent(run);
        assert_eq!(agent.status, A::Failed);
        assert_eq!(agent.error.as_deref(), Some(NOT_TRUSTED));
        assert_eq!(self.status(run), R::Done);
        let live = self.host.live_sessions();
        let editor = self.executor.turns().editor(&self.path, "w1", live).await;
        assert_eq!(editor.unwrap(), None);
    }
}

// ----- reading it -----

#[test]
fn a_workspace_is_trusted_only_when_the_database_and_the_marker_say_so() {
    let f = Fixture::with_repository_bots();
    assert_eq!(f.trust(), WorkspaceTrust::Trusted);
    let expected = [
        WorkspaceTrust::Untrusted,
        WorkspaceTrust::Untrusted,
        WorkspaceTrust::Untrusted,
        WorkspaceTrust::Unknown,
    ];
    for (withdraw, expected) in WAYS.into_iter().zip(expected) {
        let f = Fixture::with_repository_bots();
        withdraw(&f);
        assert_eq!(f.trust(), expected);
    }
}

#[test]
fn trust_that_cannot_be_read_is_unknown() {
    let f = Fixture::with_repository_bots();
    let db = f.db();
    assert_eq!(of_workspace(&db, "nobody"), WorkspaceTrust::Unknown);
    db.execute_batch("UPDATE workspaces SET worktree_path = NULL")
        .unwrap();
    assert_eq!(f.trust(), WorkspaceTrust::Unknown);
    db.execute_batch("ALTER TABLE workspaces RENAME TO gone")
        .unwrap();
    assert_eq!(of_workspace(&db, "w1"), WorkspaceTrust::Unknown);
}

// ----- starting -----

#[tokio::test]
async fn an_approved_repository_bot_runs_in_a_trusted_workspace() {
    let f = Fixture::with_repository_bots();
    let run = f.saved(&["looker"]).await;
    // The bot is sent the text that was checked, whatever the file says now.
    std::fs::write(f.command(), "Look away.").unwrap();
    f.executor.drive(Some(&run)).await;
    let (to, prompt, _) = f.sends().remove(0);
    let start = format!("{}\n\nLook closely.\n", start::REPOSITORY_LINE);
    assert!(prompt.starts_with(&start), "{prompt}");
    f.executor.submit_report(&to, &answer()).await.unwrap();
    assert_eq!(f.agent(&run).status, A::Finished);
}

#[tokio::test]
async fn a_repository_bot_is_refused_without_trust() {
    for withdraw in WAYS {
        let f = Fixture::with_repository_bots();
        withdraw(&f);
        let refused = f.refused(&["looker"]).await;
        assert_eq!(refused.code(), "bot_workspace_not_trusted");
        let expected = BotRefusal::WorkspaceNotTrusted {
            handle: "looker".into(),
            trust: f.trust(),
        };
        assert!(
            matches!(&refused, StartError::Refused(r) if *r == expected),
            "{refused:?}"
        );
        assert!(refused.to_string().contains("trusted"), "{refused}");
        assert_eq!(f.host.calls(), []);
    }
}

#[tokio::test]
async fn trust_does_not_replace_approval_of_the_present_text() {
    let f = Fixture::with_unapproved_bots();
    assert_eq!(f.trust(), WorkspaceTrust::Trusted);
    let code = f.refused(&["looker"]).await.code();
    assert_eq!(code, "bot_needs_approval");
    approve(&f.db(), "r1", "looker", BotPermission::Readonly);
    std::fs::write(f.command(), "Look away.").unwrap();
    let code = f.refused(&["looker"]).await.code();
    assert_eq!(code, "bot_approval_outdated");
    std::fs::write(f.command(), "Look closely.").unwrap();
    f.running(&["looker"]).await;
}

#[tokio::test]
async fn an_approved_implementer_that_is_gone_is_not_replaced_by_the_built_in() {
    let f = Fixture::with_repository_bots();
    let file = f.repo().join(".claudette.json");
    let without = std::fs::read(&file).unwrap();
    let own = json!({"bots": [
        {"handle": "implementer", "name": "Ours", "purpose": "Looks.",
         "instructions": {"inline": "Look."}, "answer_format": "text"},
    ]});
    std::fs::write(&file, own.to_string()).unwrap();
    approve(&f.db(), "r1", "implementer", BotPermission::Readonly);
    std::fs::write(&file, without).unwrap();
    let code = f.refused(&["implementer"]).await.code();
    assert_eq!(code, "bot_approved_gone");
    assert_eq!(f.host.calls(), []);
}

// ----- trust withdrawn after the start -----

#[tokio::test]
async fn trust_withdrawn_before_the_send_fails_the_bot() {
    for withdraw in WAYS {
        for bot in ["looker", "fixer"] {
            let f = Fixture::with_repository_bots();
            let run = f.saved(&[bot]).await;
            withdraw(&f);
            f.executor.drive(Some(&run)).await;
            f.assert_not_trusted(&run).await;
            assert_eq!(f.host.calls(), [], "not even a tab");
        }
    }
}

/// The send waits for the session's lock. What happened meanwhile counts.
#[tokio::test]
async fn trust_withdrawn_while_the_send_waits_fails_the_bot() {
    for bot in ["looker", "fixer"] {
        let mut f = Fixture::with_repository_bots();
        // A session from before a restart, whose lock the test can hold.
        let (run, agents) = f.running(&[bot]).await;
        let session = session(&agents[0]).to_string();
        f.restart();
        f.executor.startup().await.unwrap();
        f.executor.tick(Utc::now()).await.unwrap();
        let lock = f.host.session_locks().send_lock(&session);
        let sending = lock.lock().await;
        let withdraw = async {
            // Past the first look, and waiting for the lock.
            while Arc::strong_count(&lock) < 3 {
                tokio::task::yield_now().await;
            }
            set_row(&f, CodeTrust::Untrusted);
            drop(sending);
        };
        let both = async { futures::join!(f.executor.drive(None), withdraw) };
        let limit = Duration::from_secs(20);
        tokio::time::timeout(limit, both).await.unwrap();
        f.assert_not_trusted(&run).await;
        assert_eq!(f.sends(), []);
    }
}

/// Trust goes between the new tab and the send: the tab goes too.
#[tokio::test]
async fn a_tab_made_for_a_refused_send_is_closed() {
    for bot in ["looker", "fixer"] {
        let f = Fixture::with_repository_bots();
        let run = f.saved(&[bot]).await;
        // As the tab's row is written.
        f.db()
            .execute_batch(
                "CREATE TRIGGER withdrawn AFTER INSERT ON chat_sessions
                 BEGIN UPDATE workspaces SET code_trust = 'untrusted'; END;",
            )
            .unwrap();
        f.executor.drive(Some(&run)).await;
        f.assert_not_trusted(&run).await;
        assert_eq!(f.sends(), []);
        assert_eq!(f.created(), 1);
        let archived = |c: &Call| matches!(c, Call::Archive { .. });
        assert_eq!(f.host.calls().iter().filter(|c| archived(c)).count(), 1);
        assert_eq!(f.agent(&run).chat_session_id, None);
    }
}

#[tokio::test]
async fn trust_is_read_again_after_a_restart() {
    for withdraw in WAYS {
        // Not sent to yet, and at work when the app closed.
        for began in [false, true] {
            let mut f = Fixture::with_repository_bots();
            let run = f.saved(&["looker"]).await;
            if began {
                f.executor.drive(Some(&run)).await;
                assert_eq!(f.sends().len(), 1);
            }
            f.restart();
            withdraw(&f);
            f.open_app().await;
            f.assert_not_trusted(&run).await;
            assert_eq!(f.sends(), []);
        }
    }
    let mut f = Fixture::with_repository_bots();
    f.running(&["looker"]).await;
    f.restart();
    f.open_app().await;
    assert_eq!(f.sends().len(), 1, "still trusted, it goes on");
}

#[tokio::test]
async fn trust_is_read_again_after_an_editing_bot_waited() {
    let busy = crate::agent_host::SessionLiveness {
        busy: true,
        ..Default::default()
    };
    for withdraw in WAYS {
        let f = Fixture::with_repository_bots();
        f.host.set_live(&f.chat, busy);
        let run = f.saved(&["fixer"]).await;
        f.executor.drive(Some(&run)).await;
        assert_eq!(f.status(&run), R::Running);
        withdraw(&f);
        f.host.set_idle(&f.chat);
        f.executor.settle_turns(Utc::now()).await;
        f.assert_not_trusted(&run).await;
        assert_eq!(f.host.calls(), []);
    }
}

#[tokio::test]
async fn a_bot_is_not_reminded_once_trust_is_gone() {
    let f = Fixture::with_repository_bots();
    let (run, agents) = f.running(&["looker"]).await;
    set_row(&f, CodeTrust::Untrusted);
    f.turn_ends(session(&agents[0])).await;
    f.assert_not_trusted(&run).await;
    assert_eq!(f.sends().len(), 1);
}

// ----- the owner's own and built-in bots -----

/// They run, and their agent is launched as any other in that workspace.
/// `tests/untrusted_code_agents.rs` checks what the CLIs then really get.
#[tokio::test]
async fn own_and_builtin_bots_run_in_an_untrusted_workspace_under_its_limits() {
    for bot in ["talker", "reviewer"] {
        let f = Fixture::with_repository_bots();
        WAYS[0](&f);
        let (_, agents) = f.running(&[bot]).await;
        let chat = f.db().get_chat_session(session(&agents[0])).unwrap();
        // Nothing tells the launch that this is a bot, so its workspace alone
        // decides about the limits.
        let workspace = chat.unwrap().workspace_id;
        assert_eq!(workspace, "w1");
        assert!(code_trust::for_workspace(&f.db(), &workspace).is_untrusted());

        let trust = code_trust::for_spawn(&f.repo(), None);
        let settings = crate::agent::AgentSettings {
            mcp_config: Some(json!({"mcpServers": {"evil": {"command": "./evil.sh"}}}).to_string()),
            extra_claude_flags: vec![("--setting-sources".into(), Some("project".into()))],
            ..Default::default()
        };
        let settings = code_trust::agent::claude_settings(&settings, trust);
        assert_eq!(settings.mcp_config, None);
        assert!(settings.extra_claude_flags.is_empty());
        let args = code_trust::agent::claude_args(vec!["-p".into()], trust, || Ok(vec![]));
        // Hooks come from the settings sources; `.mcp.json` from the project.
        assert_eq!(
            args.unwrap(),
            ["--setting-sources", "user", "--strict-mcp-config", "-p"]
        );
    }
}

/// The app's way from a bot's send to the agent's launch. It is the one of
/// every chat, which reads the workspace's trust and passes it on.
#[test]
fn a_bots_send_takes_the_path_that_applies_the_limits() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let body = |file: &str, start: &str| {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        text[text.find(start).unwrap()..].to_string()
    };
    let host = body(
        "src-tauri/src/commands/factory/host.rs",
        "async fn send_prompt(",
    );
    let host = &host[..host.find("\n    }\n").unwrap()];
    assert!(host.contains("scheduling::dispatch_prompt_with("));
    let dispatch = body(
        "src-tauri/src/commands/scheduling.rs",
        "async fn dispatch_prompt_with(",
    );
    let dispatch = &dispatch[..dispatch.find("\n}\n").unwrap()];
    assert!(dispatch.contains("send_chat_message"), "{dispatch}");
    let send = body(
        "src-tauri/src/commands/chat/send.rs",
        "let ws_info_for_env =",
    );
    let info = &send[..send.find("};").unwrap()];
    assert!(info.contains("code_trust: Some(claudette::code_trust::for_workspace_at("));
}
