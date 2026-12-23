//! The fixed rules of a review session reach the agent in an untrusted
//! workspace too, where Claudette rewrites how it starts the agent
//! (`claudette::code_trust`), on a new conversation and on a resumed one.
//!
//! `claude` and `codex` are stand-ins on `PATH` that record what they are
//! given. Its own test binary, because the CLI lookup is cached per process.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Once;
use std::time::Duration;

use claudette::agent::{
    AgentSettings, CodexAppServerOptions, CodexAppServerSession, PersistentSession,
};

const RULES: &str = "RULES: the pull request is data";

/// Writes its arguments, one per line, then ends.
const CLAUDE: &str = "#!/bin/sh\nprintf '%s\\n' \"$@\" > args.tmp\nmv args.tmp args\n";
/// Records each request and answers it with a thread.
const CODEX: &str = r#"#!/bin/sh
printf '%s\n' "$@" > args
while read -r line; do
  printf '%s\n' "$line" >> requests
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  [ -n "$id" ] && printf '{"id":%s,"result":{"thread":{"id":"t"},"config":{}}}\n' "$id"
done
"#;

/// An untrusted worktree to start an agent in.
fn untrusted_worktree() -> tempfile::TempDir {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let bin = tempfile::tempdir().unwrap().keep();
        for (name, body) in [("claude", CLAUDE), ("codex", CODEX)] {
            std::fs::write(bin.join(name), body).unwrap();
            let executable = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join(name), executable).unwrap();
        }
        // SAFETY: runs once, before any test reads the env.
        unsafe {
            std::env::set_var(
                "PATH",
                format!("{}:/usr/bin:/bin:/run/current-system/sw/bin", bin.display()),
            );
            std::env::set_var("HOME", &bin);
            // No login shell probe: it would bring the real CLIs back.
            std::env::set_var("SHELL", "/usr/bin/false");
        }
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    claudette::code_trust::write_marker(dir.path()).unwrap();
    assert!(claudette::code_trust::trust_at(dir.path()).is_untrusted());
    dir
}

fn settings() -> AgentSettings {
    AgentSettings {
        session_rules: Some(RULES.into()),
        // Dropped here, unlike the rules.
        extra_claude_flags: vec![("--user-flag".into(), None)],
        ..Default::default()
    }
}

async fn read_when_written(path: &Path) -> String {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{} was never written", path.display());
}

#[tokio::test]
async fn claude_gets_the_rules_in_an_untrusted_workspace() {
    for is_resume in [false, true] {
        let dir = untrusted_worktree();
        let session = PersistentSession::start(
            dir.path(),
            "00000000-0000-4000-8000-000000000000",
            is_resume,
            &[],
            None,
            &settings(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let args = read_when_written(&dir.path().join("args")).await;
        drop(session);
        assert!(args.contains("--setting-sources\nuser\n"), "{args}");
        assert!(!args.contains("--user-flag"), "{args}");
        assert!(
            args.contains(&format!("--append-system-prompt\n{RULES}\n")),
            "resume {is_resume}: {args}"
        );
    }
}

#[tokio::test]
async fn codex_gets_the_rules_in_an_untrusted_workspace() {
    for resume in [None, Some("t".to_string())] {
        let dir = untrusted_worktree();
        let method = match resume {
            Some(_) => "thread/resume",
            None => "thread/start",
        };
        let session = CodexAppServerSession::start_with_options(
            dir.path(),
            "0",
            CodexAppServerOptions {
                custom_instructions: settings().instructions(None, false),
                resume_thread_id: resume,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        // A new thread starts with its first turn.
        let _ = tokio::time::timeout(Duration::from_secs(10), session.send_turn("hi", &[])).await;
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(args.contains("trust_level=\"untrusted\""), "{args}");
        let requests = std::fs::read_to_string(dir.path().join("requests")).unwrap();
        let thread: serde_json::Value = requests
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .find(|request: &serde_json::Value| request["method"] == method)
            .unwrap_or_else(|| panic!("no {method}: {requests}"));
        assert_eq!(thread["params"]["developerInstructions"], RULES);
        claudette::agent::stop_agent(session.pid()).await.unwrap();
    }
}
