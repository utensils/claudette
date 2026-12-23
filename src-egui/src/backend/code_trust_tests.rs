use super::*;
use crate::backend::turn::test_live::Fixture;

fn request(id: &str) -> AllowRequest {
    AllowRequest {
        request_id: id.into(),
        workspace_id: "w1".into(),
        workspace_name: "review-7".into(),
        head_sha: "abc".into(),
    }
}

const LONG: Duration = Duration::from_secs(60);

#[tokio::test]
async fn a_request_waits_for_the_users_answer() {
    for answer in [Answer::Allowed { changed: true }, Answer::Declined] {
        let waiting = Waiting::default();
        let sent = answer.clone();
        let got = waiting
            .ask(request("r1"), LONG, |shown| {
                assert_eq!(shown.head_sha, "abc");
                assert!(waiting.take("another").is_none());
                let (_, reply) = waiting.take("r1").unwrap();
                reply.send(sent).unwrap();
            })
            .await;
        assert_eq!(got, Ok(answer));
        assert!(waiting.take("r1").is_none());
    }
}

#[tokio::test]
async fn an_unanswered_request_ends_without_permission() {
    let waiting = Waiting::default();
    let got = waiting
        .ask(request("r1"), Duration::from_millis(5), |_| {})
        .await;
    assert_eq!(got, Ok(Answer::TimedOut));
    assert!(
        waiting.take("r1").is_none(),
        "a late answer changes nothing"
    );
}

#[tokio::test]
async fn a_second_request_does_not_stack_up() {
    let waiting = Waiting::default();
    let first = waiting.ask(request("r1"), Duration::from_millis(100), |_| {});
    let second = async {
        tokio::task::yield_now().await;
        waiting.ask(request("r2"), LONG, |_| panic!("shown")).await
    };
    let (first, second) = tokio::join!(first, second);
    assert!(second.unwrap_err().contains("already asking"));
    assert_eq!(first, Ok(Answer::TimedOut));
}

/// A workspace in a real worktree, marked untrusted.
fn untrusted() -> (Fixture, String) {
    let f = Fixture::new();
    let worktree = f.dir.path().join("wt");
    let git = |args: &[&str]| {
        let out = claudette::process::std_command(claudette::git::resolve_git_path_blocking())
            .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(f.dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "wt"]);
    git(&["-C", "wt", "commit", "-q", "--allow-empty", "-m", "c"]);
    let sha = git(&["-C", "wt", "rev-parse", "HEAD"]);
    claudette::code_trust::write_marker(&worktree).unwrap();
    let mut ws = crate::state::tests_support::workspace("w1");
    ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
    ws.code_trust = CodeTrust::Untrusted;
    f.db().insert_workspace(&ws).unwrap();
    (f, sha)
}

fn stored(f: &Fixture) -> CodeTrust {
    claudette::code_trust::for_workspace(&f.db(), "w1")
}

/// Any program can reach the local socket, an agent in the untrusted workspace
/// itself included, so a request from it opens nothing by itself.
#[tokio::test]
async fn the_local_socket_only_asks_and_the_answer_in_the_app_decides() {
    let (f, sha) = untrusted();
    let waiting = Waiting::default();
    let timed_out = ask_with(&f.w, &waiting, "w1", Duration::from_millis(5)).await;
    assert!(timed_out.unwrap_err().contains("Nobody answered"));
    assert!(stored(&f).is_untrusted());

    for allowed in [false, true] {
        f.events.try_iter().for_each(drop);
        let answered = async {
            loop {
                tokio::time::sleep(Duration::from_millis(5)).await;
                let shown = f.events.try_iter().find_map(|event| match event {
                    Event::Trust(update) => match *update {
                        TrustUpdate::Requested(request) => Some(request),
                        _ => None,
                    },
                    _ => None,
                });
                let Some(shown) = shown else { continue };
                assert_eq!(shown.head_sha, sha);
                let result = answer(&f.w, &waiting, &shown.request_id, allowed).await;
                assert_eq!(result, Ok(allowed));
                break;
            }
        };
        let (asked, ()) = tokio::join!(ask_with(&f.w, &waiting, "w1", LONG), answered);
        if allowed {
            assert_eq!(asked, Ok(true));
        } else {
            assert!(asked.unwrap_err().contains("Declined"));
        }
        assert_eq!(stored(&f).is_trusted(), allowed);
    }
    // Nothing to ask any more.
    assert_eq!(ask_with(&f.w, &waiting, "w1", LONG).await, Ok(false));
}

/// What the user was shown is what they allow.
#[tokio::test]
async fn a_moved_head_is_not_allowed_and_an_allowed_one_is_announced() {
    let (f, sha) = untrusted();
    assert_eq!(head(&f.w, "w1").await, Ok(sha.clone()));
    let other = "0".repeat(sha.len());
    assert!(allow(&f.w, "w1", &other).await.is_err());
    assert!(stored(&f).is_untrusted());
    f.events.try_iter().for_each(drop);

    assert_eq!(allow(&f.w, "w1", &sha).await, Ok(true));
    let events: Vec<Event> = f.events.try_iter().collect();
    // The window's row, and the event paired clients get.
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Trust(update)
        if matches!(**update, TrustUpdate::Changed { code_trust: CodeTrust::Trusted, .. })))
    );
    let wire = events
        .iter()
        .filter_map(crate::backend::remote::forward::wire);
    let kinds: Vec<_> = wire
        .map(|(name, value)| (name, value["kind"].clone()))
        .collect();
    assert!(
        kinds.contains(&("workspaces-changed", "code_trust_changed".into())),
        "{kinds:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn stopping_a_workspace_ends_its_agents_and_terminals_only() {
    let f = Fixture::new();
    let (mine, other) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let (mine, other) = (mine.to_string(), other.to_string());
    let sleep = || {
        let mut command = claudette::process::std_command("sleep");
        command.arg("60").spawn().unwrap()
    };
    let mut kept = Vec::new();
    let mut children = Vec::new();
    for ws in [&mine, &other] {
        let chat = f.workspace(ws);
        let (agent, terminal) = (sleep(), sleep());
        kept.push(f.live(ws, &chat, "full", agent.id()).await);
        let shell = crate::terminal::open_shells::Shell::register(ws);
        shell.start(|| Ok(()), |()| Some(terminal.id())).unwrap();
        children.push((chat, agent, terminal, shell));
    }

    WorkspaceSessions(&f.w).stop_sessions(&mine).await.unwrap();

    let mut ended = |i: usize| {
        let (_, agent, terminal, _) = &mut children[i];
        let done = |child: &mut std::process::Child| child.try_wait().unwrap().is_some();
        (done(agent), done(terminal))
    };
    for _ in 0..100 {
        if ended(0) == (true, true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(ended(0), (true, true));
    assert_eq!(ended(1), (false, false));
    let live = f.w.runtime.sessions.lock().await;
    assert_eq!(live.keys().collect::<Vec<_>>(), [&children[1].0]);
    drop(live);
    for (_, agent, terminal, _) in &mut children {
        for child in [agent, terminal] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A process that would not end on the first try is not forgotten: its parent
/// may be gone, and then nothing else leads to it.
#[cfg(unix)]
#[tokio::test]
async fn what_survived_a_stop_is_stopped_by_the_next() {
    let f = Fixture::new();
    f.workspace("w1");
    let mut child = claudette::process::std_command("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let left = ProcessId::of(child.id());
    f.w.runtime.keep_survivors("w1", vec![left]);
    WorkspaceSessions(&f.w)
        .stop_sessions("other")
        .await
        .unwrap();
    assert!(left.is_running());
    WorkspaceSessions(&f.w).stop_sessions("w1").await.unwrap();
    assert!(!left.is_running());
    child.wait().unwrap();
}

/// A second window has the same database and its own idea of what runs.
#[cfg(unix)]
#[tokio::test]
async fn another_windows_agent_keeps_the_files_as_they_are() {
    let (f, _) = untrusted();
    let chat = f.db().default_session_id_for_workspace("w1").unwrap();
    let mut agent = claudette::process::std_command("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let _kept = f.live("w1", &chat.unwrap(), "full", agent.id()).await;
    let mut second = f.w.clone();
    second.runtime = Default::default();
    second.running = Default::default();
    let replace = async |w: &Worker| {
        let mut db = f.db();
        let hooks = claudette::ops::NoopHooks;
        let sessions = WorkspaceSessions(w);
        let files = async { Ok(()) };
        code_trust::replace_with_untrusted(&mut db, &hooks, &sessions, "w1", files).await
    };
    let refused = replace(&second).await.unwrap_err().to_string();
    assert!(refused.contains("another Claudette window"), "{refused}");
    assert!(ProcessId::of(agent.id()).is_running());
    // The window it runs in can stop it.
    replace(&f.w).await.unwrap();
    agent.wait().unwrap();
}

/// Without the list of what an agent started, stopping the agent would lose
/// the rest for good: the next try could not find it any more.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_whose_children_are_unknown_is_kept_for_the_next_try() {
    use crate::backend::agent_runtime::reap::UNREADABLE;
    let f = Fixture::new();
    let chat = f.workspace("w1");
    let mut agent = claudette::process::std_command("sh")
        .args(["-c", "sleep 60 & echo $!; wait"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut out = std::io::BufReader::new(agent.stdout.take().unwrap());
    std::io::BufRead::read_line(&mut out, &mut line).unwrap();
    let watcher = ProcessId::of(line.trim().parse().unwrap());
    let pid = agent.id();
    let _process = f.live("w1", &chat, "full", pid).await;

    UNREADABLE.lock().unwrap().push(pid);
    let stopped = WorkspaceSessions(&f.w).stop_sessions("w1").await;
    assert!(stopped.unwrap_err().contains("process list"));
    assert!(ProcessId::of(pid).is_running());
    assert!(f.w.runtime.sessions.lock().await.contains_key(&chat));

    UNREADABLE.lock().unwrap().retain(|p| *p != pid);
    WorkspaceSessions(&f.w).stop_sessions("w1").await.unwrap();
    assert!(!ProcessId::of(pid).is_running() && !watcher.is_running());
    assert!(f.w.runtime.sessions.lock().await.is_empty());
    agent.wait().unwrap();
}
