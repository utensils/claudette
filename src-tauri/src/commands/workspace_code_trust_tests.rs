use super::*;

fn request(id: &str) -> AllowRequest {
    AllowRequest {
        request_id: id.into(),
        workspace_id: "w1".into(),
        workspace_name: "review-7".into(),
        head_sha: "abc".into(),
    }
}

const LONG: Duration = Duration::from_secs(60);

/// An agent can always reach the socket, whatever env the CLI checks.
#[test]
fn only_a_paired_device_allows_without_a_dialog() {
    assert!(must_ask(Caller::LocalCli));
    assert!(!must_ask(Caller::PairedRemote));
}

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

#[cfg(unix)]
#[tokio::test]
async fn stopping_a_workspace_closes_its_terminals_only() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};

    let dir = tempfile::tempdir().unwrap();
    let state = crate::state::AppState::new(
        dir.path().join("db"),
        dir.path().join("worktrees"),
        claudette::plugin_runtime::PluginRegistry::discover(dir.path()),
    );
    let mut pids = Vec::new();
    for (id, workspace_id) in [(1, "w1"), (2, "other")] {
        let pair = native_pty_system().openpty(PtySize::default()).unwrap();
        let mut command = CommandBuilder::new("/bin/sleep");
        command.arg("60");
        let child = pair.slave.spawn_command(command).unwrap();
        pids.push(child.process_id().unwrap());
        let handle = crate::state::PtyHandle {
            workspace_id: workspace_id.into(),
            writer: Mutex::new(pair.master.take_writer().unwrap()),
            master: Mutex::new(pair.master),
            child: Mutex::new(child),
            tracker_cancel: None,
        };
        state.ptys.write().await.insert(id, handle);
    }

    WorkspaceSessions(&state).stop_sessions("w1").await.unwrap();

    let alive = |pid: u32| {
        let probe = claudette::process::std_command("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status();
        probe.unwrap().success()
    };
    assert!(!alive(pids[0]));
    assert!(alive(pids[1]));
    assert_eq!(state.ptys.read().await.keys().collect::<Vec<_>>(), [&2]);
    crate::pty::close_workspace_ptys("other", &state).await;
}
