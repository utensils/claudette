use std::collections::HashMap;

use claudette::model::{Repository, Workspace};

use super::*;

fn settings(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn ws() -> Workspace {
    super::super::fixtures::workspace("ws-1", "r1", "feature-x")
}

fn repo() -> Repository {
    super::super::fixtures::repository("r1", "repo", 0)
}

fn trigger<'a>(
    kind: Kind,
    w: Option<&'a Workspace>,
    r: Option<&'a Repository>,
    focused: bool,
) -> Trigger<'a> {
    Trigger {
        kind,
        workspace_id: Some("ws-1"),
        workspace: w,
        repo: r,
        base_branch: None,
        asking: false,
        focused,
    }
}

/// A command that runs right after launch, before git named the base branch
/// of a repository that has none stored.
#[test]
fn a_command_waits_for_the_base_branch() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut cmd = claudette::process::std_command("git");
        cmd.args(["-c", "user.name=t", "-c", "user.email=t@t"]);
        let out = cmd.current_dir(dir.path()).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}");
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "."]);
    git(&["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
    let (w, mut r) = (ws(), repo());
    r.path = dir.path().to_string_lossy().into_owned();
    r.base_branch = None;
    let db_path = dir.path().join("claudette.db");
    let db = claudette::db::Database::open(&db_path).unwrap();
    db.insert_repository(&r).unwrap();

    let s = settings(&[("notification_command", "say done")]);
    let early = |repo: &Repository| {
        let mut tr = trigger(Kind::Finished, Some(&w), Some(repo), true);
        tr.base_branch = Some("");
        tr.asking = true;
        plan(&s, &tr)
    };
    let p = early(&r);
    let (guessed, (_, mut env)) = (p.guessed.unwrap(), p.command.unwrap());
    assert_eq!(env.default_branch, "main");
    guessed.settle(&db_path, &mut env, HELPER_TIMEOUT);
    assert_eq!(env.default_branch, "origin/trunk");
    // Stored meanwhile.
    db.update_repository_base_branch(&r.id, Some("origin/next"))
        .unwrap();
    guessed.settle(&db_path, &mut env, HELPER_TIMEOUT);
    assert_eq!(env.default_branch, "origin/next");

    // Nothing to wait for: it is stored, or git has been asked.
    assert!(early(&repo()).guessed.is_none());
    let p = plan(&s, &trigger(Kind::Finished, Some(&w), Some(&r), true));
    assert!(p.guessed.is_none() && p.command.is_some());
}

#[test]
fn sound_falls_back_per_event_then_global_then_legacy() {
    let s = settings(&[
        ("notification_sound_ask", "Glass"),
        ("notification_sound", "Pop"),
    ]);
    assert_eq!(system_sound(&s, Kind::Ask), "Glass");
    assert_eq!(system_sound(&s, Kind::Plan), "Pop");
    let legacy = settings(&[("audio_notifications", "false")]);
    assert_eq!(system_sound(&legacy, Kind::Finished), "None");
    assert_eq!(system_sound(&settings(&[]), Kind::Finished), "Default");
}

#[test]
fn muted_zero_volume_and_openpeon_sources() {
    assert_eq!(
        resolve_sound(&settings(&[("cesp_muted", "true")]), Kind::Ask),
        Sound::None
    );
    assert_eq!(
        resolve_sound(&settings(&[("cesp_volume", "0")]), Kind::Ask),
        Sound::None
    );
    assert_eq!(
        resolve_sound(&settings(&[("sound_source", "openpeon")]), Kind::Plan),
        Sound::Cesp { event: "plan" }
    );
    assert_eq!(
        resolve_sound(&settings(&[("cesp_volume", "0.5")]), Kind::Finished),
        Sound::System {
            name: "Default".into(),
            volume: 0.5
        }
    );
    assert_eq!(
        resolve_sound(
            &settings(&[("notification_sound_error", "None")]),
            Kind::Error
        ),
        Sound::None
    );
}

#[test]
fn banner_only_when_unfocused() {
    let (w, r) = (ws(), repo());
    let s = settings(&[]);
    let p = plan(&s, &trigger(Kind::Ask, Some(&w), Some(&r), true));
    assert!(p.banner.is_none());
    let p = plan(&s, &trigger(Kind::Ask, Some(&w), Some(&r), false));
    let b = p.banner.expect("banner");
    assert_eq!(b.title, "Claudette — Input Required");
    assert_eq!(b.body, "feature-x is waiting for your response");
    let p = plan(&s, &trigger(Kind::Finished, Some(&w), Some(&r), false));
    assert_eq!(p.banner.unwrap().body, "feature-x: Work complete");
    // Session start never shows a banner.
    let p = plan(&s, &trigger(Kind::SessionStart, Some(&w), Some(&r), false));
    assert!(p.banner.is_none());
}

#[test]
fn banner_uses_the_language_setting() {
    let (w, r) = (ws(), repo());
    let s = settings(&[("language", "fr")]);
    let p = plan(&s, &trigger(Kind::Plan, Some(&w), Some(&r), false));
    let en = claudette::i18n::t(claudette::i18n::Locale::En, "notification_title");
    let fr = claudette::i18n::t(claudette::i18n::Locale::Fr, "notification_title");
    assert_eq!(p.banner.unwrap().title, fr);
    assert!(!fr.is_empty() && !en.is_empty());
}

#[test]
fn command_carries_the_workspace_env() {
    let (w, r) = (ws(), repo());
    let s = settings(&[("notification_command", "  say done  ")]);
    let p = plan(&s, &trigger(Kind::Finished, Some(&w), Some(&r), true));
    let (cmd, env) = p.command.expect("command");
    assert_eq!(cmd, "say done");
    assert_eq!(env.workspace_name, "feature-x");
    assert_eq!(env.workspace_id, "ws-1");
    assert_eq!(env.root_path, "/src/repo");
    assert_eq!(env.default_branch, "develop");
    assert_eq!(env.branch_name, "claudette/feature-x");

    let c = build_notification_command(&cmd, &env).expect("built");
    let envs: HashMap<String, String> = c
        .get_envs()
        .filter_map(|(k, v)| Some((k.to_string_lossy().into(), v?.to_string_lossy().into())))
        .collect();
    assert_eq!(envs["CLAUDETTE_WORKSPACE_NAME"], "feature-x");
    assert_eq!(envs["CLAUDETTE_DEFAULT_BRANCH"], "develop");
    #[cfg(not(windows))]
    {
        assert_eq!(c.get_program(), "sh");
        let args: Vec<_> = c
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args, ["-c", "say done"]);
    }
}

#[test]
fn command_rules_match_the_desktop_app() {
    let r = repo();
    let s = settings(&[("notification_command", "say hi")]);
    // Attention without a workspace row still runs, with a partial env.
    let p = plan(&s, &trigger(Kind::Ask, None, Some(&r), true));
    let (_, env) = p.command.expect("partial env");
    assert_eq!(env.workspace_id, "ws-1");
    assert_eq!(env.default_branch, "main");
    // Completion needs the row; session start never runs the command.
    assert!(
        plan(&s, &trigger(Kind::Finished, None, None, true))
            .command
            .is_none()
    );
    let w = ws();
    assert!(
        plan(&s, &trigger(Kind::SessionStart, Some(&w), None, true))
            .command
            .is_none()
    );
    // Empty or bare-keyword commands build nothing.
    let env = workspace_env("ws-1", Some(&w), None, Some("trunk"));
    assert_eq!(env.default_branch, "trunk");
    assert!(build_notification_command("   ", &env).is_none());
    #[cfg(not(windows))]
    assert!(build_notification_command("done", &env).is_none());
}

#[test]
fn banner_text_travels_as_argv() {
    let b = Banner {
        title: "T \"quoted\"".into(),
        body: "B'; do shell script \"rm -rf /\"".into(),
    };
    let c = banner_command(&b).expect("platform banner");
    #[cfg(target_os = "macos")]
    {
        assert_eq!(c.get_program(), "osascript");
        let args: Vec<_> = c
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args[args.len() - 2], b.title);
        assert_eq!(args[args.len() - 1], b.body);
        assert!(args.iter().filter(|a| a.contains("rm -rf")).count() == 1);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = c;
}

#[test]
fn slots_cap_in_flight_and_release_on_drop() {
    let slots = Slots::new(2);
    let a = slots.try_acquire().expect("first");
    let _b = slots.try_acquire().expect("second");
    assert!(slots.try_acquire().is_none(), "third is over the cap");
    drop(a);
    assert!(slots.try_acquire().is_some(), "a freed slot is reusable");
}

#[cfg(unix)]
#[test]
fn hung_helper_is_killed_at_the_timeout() {
    let slots = Slots::new(1);
    let slot = slots.try_acquire().expect("slot");
    let mut c = claudette::process::std_command("sleep");
    c.arg("30");
    let started = Instant::now();
    let finished = run_bounded(c, Duration::from_millis(200));
    drop(slot);
    assert!(!finished, "sleep 30 must be reported as timed out");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "killed promptly"
    );
    assert!(slots.try_acquire().is_some(), "slot released afterwards");
}

#[cfg(unix)]
#[test]
fn quick_helper_finishes_normally() {
    let c = claudette::process::std_command("true");
    assert!(run_bounded(c, Duration::from_secs(5)));
}

/// A repository on a share that is gone: git never answers.
#[cfg(unix)]
#[test]
fn a_command_does_not_wait_for_a_git_that_hangs() {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let run = |program: &str, args: &[&str]| {
        let mut cmd = claudette::process::std_command(program);
        let out = cmd.current_dir(dir.path()).args(args).output().unwrap();
        assert!(out.status.success(), "{program} {args:?}");
    };
    run("git", &["init", "-q"]);
    // Reading a pipe waits for someone to write.
    let config = dir.path().join(".git/config");
    std::fs::remove_file(&config).unwrap();
    run("mkfifo", &[".git/config"]);
    let guessed = Guessed {
        repo_id: "r1".into(),
        path: dir.path().to_string_lossy().into_owned(),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let db_path = dir.path().join("claudette.db");
    std::thread::spawn(move || {
        let mut env = workspace_env("ws-1", Some(&ws()), None, None);
        guessed.settle(&db_path, &mut env, Duration::from_millis(500));
        let _ = tx.send(env.default_branch);
    });
    let branch = rx.recv_timeout(Duration::from_secs(20));
    assert_eq!(branch.as_deref(), Ok("main"), "the guess stays");
    // A pipe that nobody waits to read can't be opened for writing.
    std::thread::sleep(Duration::from_millis(500));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).custom_flags(libc::O_NONBLOCK);
    assert!(options.open(&config).is_err(), "git was left running");
}
