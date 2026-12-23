use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::controller::{Controller, Directive, Indicator, Phase};
use super::engine::{self, Availability, EngineEvent, Sink, SpeechEngine};
use super::{PLATFORM_ENABLED_KEY, Source, VoiceAction, VoiceCmd, VoiceUpdate};
use crate::backend::Command;
use crate::state::AppState;

// Linux has no system provider to set up.
#[cfg(any(windows, all(target_os = "macos", claudette_speech_bridge)))]
mod consent;

/// Counts every engine call; `start` keeps the sink so a test can feed it.
struct Fake {
    availability: Availability,
    prepared: Availability,
    start_error: Option<String>,
    availability_calls: AtomicUsize,
    prepare_calls: AtomicUsize,
    start_calls: AtomicUsize,
    stop_calls: AtomicUsize,
    sink: Mutex<Option<Sink>>,
}

impl Fake {
    fn new(availability: Availability, prepared: Availability) -> Self {
        Self {
            availability,
            prepared,
            start_error: None,
            availability_calls: AtomicUsize::new(0),
            prepare_calls: AtomicUsize::new(0),
            start_calls: AtomicUsize::new(0),
            stop_calls: AtomicUsize::new(0),
            sink: Mutex::new(None),
        }
    }

    fn ready() -> Self {
        Self::new(Availability::Ready, Availability::Ready)
    }

    fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.availability_calls.load(Ordering::SeqCst),
            self.prepare_calls.load(Ordering::SeqCst),
            self.start_calls.load(Ordering::SeqCst),
            self.stop_calls.load(Ordering::SeqCst),
        )
    }

    fn feed(&self, event: EngineEvent) {
        let sink = self.sink.lock().unwrap();
        (sink.as_ref().expect("started"))(event);
    }
}

impl SpeechEngine for Fake {
    fn availability(&self) -> Availability {
        self.availability_calls.fetch_add(1, Ordering::SeqCst);
        self.availability.clone()
    }

    fn prepare(&self) -> Availability {
        self.prepare_calls.fetch_add(1, Ordering::SeqCst);
        self.prepared.clone()
    }

    fn start(&self, sink: Sink) -> Result<(), String> {
        self.start_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(e) = &self.start_error {
            return Err(e.clone());
        }
        *self.sink.lock().unwrap() = Some(sink);
        Ok(())
    }

    fn stop(&self) {
        self.stop_calls.fetch_add(1, Ordering::SeqCst);
    }
}

fn recorder() -> (engine::Emit, Arc<Mutex<Vec<VoiceUpdate>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = log.clone();
    (Arc::new(move |u| sink.lock().unwrap().push(u)), log)
}

fn noop_sink() -> Sink {
    Box::new(|_| {})
}

// --- Privacy-prompt contract ------------------------------------------------

#[test]
fn voice_availability_and_construction_never_prepare_or_start() {
    let fake = Fake::new(
        Availability::NeedsPermission("ask".into()),
        Availability::Ready,
    );
    let controller = Controller::default();
    let ui = super::VoiceUi::default();
    for _ in 0..3 {
        let _ = fake.availability();
    }
    assert_eq!(controller.phase(), &Phase::Idle);
    assert_eq!(ui.indicator("cs"), Indicator::Idle);
    assert_eq!(fake.counts(), (3, 0, 0, 0));
}

#[test]
fn voice_default_app_state_sends_no_voice_command() {
    // Launch builds an `AppState`; nothing voice-related may be queued.
    let s = AppState::default();
    assert!(
        !s.outbox.iter().any(|c| matches!(c, Command::Voice(_))),
        "launch queued a voice command"
    );
    assert_eq!(s.voice.controller.phase(), &Phase::Idle);
}

#[test]
fn voice_begin_checks_then_prepares_then_starts() {
    let fake = Fake::ready();
    assert_eq!(
        engine::begin(&fake, Source::Mic, || true, noop_sink()),
        Ok(true)
    );
    assert_eq!(fake.counts(), (1, 1, 1, 0));
}

#[test]
fn voice_begin_unavailable_never_prepares() {
    let fake = Fake::new(
        Availability::Unavailable("no bridge".into()),
        Availability::Ready,
    );
    assert_eq!(
        engine::begin(&fake, Source::Mic, || true, noop_sink()),
        Err("no bridge".to_string())
    );
    assert_eq!(fake.counts(), (1, 0, 0, 0));
}

#[test]
fn voice_begin_denied_permission_never_starts() {
    let fake = Fake::new(
        Availability::NeedsPermission("ask".into()),
        Availability::Unavailable("Microphone access is off.".into()),
    );
    assert_eq!(
        engine::begin(&fake, Source::Mic, || true, noop_sink()),
        Err("Microphone access is off.".to_string())
    );
    assert_eq!(fake.counts(), (1, 1, 0, 0));
}

/// Code lines only (doc and line comments dropped).
fn code(src: &str) -> String {
    src.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The body of `fn <name>` in `src` (up to the next line that is a lone `}`
/// at the same indent).
fn body<'a>(src: &'a str, signature: &str) -> &'a str {
    let start = src
        .find(signature)
        .unwrap_or_else(|| panic!("missing {signature}"));
    let indent = src[..start].rsplit('\n').next().unwrap_or("");
    let close = format!("\n{indent}}}\n");
    let end = src[start..].find(&close).map(|e| start + e).unwrap();
    &src[start..end]
}

#[test]
fn voice_prepare_is_only_called_from_the_two_click_paths() {
    let sources = [
        ("mod.rs", code(include_str!("mod.rs"))),
        ("controller.rs", code(include_str!("controller.rs"))),
        ("engine.rs", code(include_str!("engine.rs"))),
        ("macos.rs", code(include_str!("macos.rs"))),
        ("unsupported.rs", code(include_str!("unsupported.rs"))),
        ("app.rs", code(include_str!("../../app.rs"))),
        ("main.rs", code(include_str!("../../main.rs"))),
        ("state.rs", code(include_str!("../../state.rs"))),
        ("hotkeys.rs", code(include_str!("hotkeys.rs"))),
        (
            "composer.rs",
            code(include_str!("../../views/chat/composer.rs")),
        ),
    ];
    // Exactly two `.prepare()` calls in the shell: the mic's in
    // `engine::begin` and the Settings button's in `engine::set_up`.
    let calls: Vec<&str> = sources
        .iter()
        .filter(|(_, src)| src.contains(".prepare()"))
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(calls, ["engine.rs"], "prepare() called outside engine.rs");
    let engine_src = &sources[2].1;
    assert_eq!(engine_src.matches(".prepare()").count(), 2);
    assert!(body(engine_src, "pub fn begin(").contains("engine.prepare()"));
    let set_up = body(engine_src, "pub fn set_up(");
    assert!(set_up.contains("NeedsPermission(_) => engine.prepare()"));
    assert!(!set_up.contains(".start("));
    // `begin` runs only from `run_start`, which only `VoiceCmd::Start` runs.
    assert_eq!(engine_src.matches("begin(engine,").count(), 1);
    assert!(body(engine_src, "pub fn run_start(").contains("begin(engine,"));
    let mod_src = &sources[0].1;
    assert_eq!(mod_src.matches("engine::run_start(").count(), 1);
    assert!(
        body(mod_src, "pub async fn dispatch(").contains("engine::run_start("),
        "run_start must stay inside the Start command"
    );
    // `set_up` runs only for `VoiceCmd::Prepare`, which only `SetUp` sends.
    let set_ups: usize = sources
        .iter()
        .map(|(_, src)| src.matches("set_up(").count())
        .sum();
    assert_eq!(set_ups, 2, "set_up called outside dispatch");
    assert!(body(mod_src, "pub async fn dispatch(").contains("engine::set_up(&ENGINE)"));
    assert!(body(mod_src, "pub fn apply(").contains("s.send(Command::Voice(VoiceCmd::Prepare))"));
    // Only the shared mic and shortcut toggle may issue a Start.
    let starts: usize = sources
        .iter()
        .map(|(_, src)| src.matches("VoiceCmd::Start {").count())
        .sum();
    assert_eq!(starts, 2, "Start sent outside toggle (or not matched)");
    assert!(body(mod_src, "fn toggle(").contains("VoiceCmd::Start {"));
    // The engine static is never reached from launch code.
    for (name, src) in &sources[5..] {
        assert!(!src.contains("ENGINE"), "{name} touches the voice engine");
        assert!(!src.contains("voice::engine"), "{name} reaches the engine");
    }
    // The bridge's prompting entry is called only inside `fn prepare`.
    let mac = &sources[3].1;
    assert_eq!(mac.matches("claudette_egui_speech_prepare(").count(), 2);
    assert!(body(mac, "fn prepare(&self)").contains("claudette_egui_speech_prepare("));
    assert!(!body(mac, "fn availability(&self)").contains("prepare"));
}

/// Every source file of the app with code outside `backend/voice/` that
/// contains `needle`, tests excluded.
fn users_of(needle: &str) -> Vec<String> {
    fn walk(dir: &std::path::Path, needle: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "tests" && !path.ends_with("backend/voice") {
                    walk(&path, needle, out);
                }
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                let src = std::fs::read_to_string(&path).unwrap();
                let shipped = src.split("#[cfg(test)]\nmod tests").next().unwrap();
                out.extend(code(shipped).matches(needle).map(|_| name.clone()));
            }
        }
    }
    let mut out = Vec::new();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    walk(&src, needle, &mut out);
    out
}

#[test]
fn only_two_user_clicks_can_lead_to_a_permission_prompt() {
    // "Set up permissions" in Settings.
    assert_eq!(users_of("VoiceAction::SetUp"), ["speech.rs"]);
    let speech = code(include_str!(
        "../../views/settings/sections/system/plugins/speech.rs"
    ));
    let button = body(&speech, "fn set_up_permissions(");
    let click = button.find(".clicked()").expect("a click");
    assert!(click < button.find("VoiceAction::SetUp").unwrap());
    // The composer mic. A shortcut starts without prompting (`Source`).
    assert_eq!(users_of("VoiceAction::Toggle"), ["composer.rs"]);
    let composer = code(include_str!("../../views/chat/composer.rs"));
    let toolbar = body(&composer, "fn toolbar_right(");
    let click = toolbar.find("mic_button(ui, s, t, mic, cs).clicked()");
    assert!(click.expect("a click") < toolbar.find("VoiceAction::Toggle").unwrap());
    // Nothing goes around them.
    for command in ["VoiceCmd::Prepare", "VoiceCmd::Start", ".prepare()"] {
        assert_eq!(users_of(command), [""; 0], "{command}");
    }
}

#[test]
fn voice_swift_status_never_requests_authorization() {
    let offline = code(include_str!("offline.rs"));
    assert_eq!(offline.matches("claudette_egui_local_prepare(").count(), 2);
    assert!(body(&offline, "fn prepare(&self)").contains("claudette_egui_local_prepare("));
    assert!(!body(&offline, "fn availability(&self)").contains("prepare"));
    let swift = code(include_str!("../../../native/LiveSpeech.swift"));
    let local = body(&swift, "public func claudette_egui_local_status(");
    assert!(local.contains("speechStatus(prepare: false, microphoneOnly: true)"));
    let prompt = body(&swift, "public func claudette_egui_local_prepare(");
    assert!(prompt.contains("speechStatus(prepare: true, microphoneOnly: true)"));
    let check = body(&swift, "private func speechStatus(");
    assert!(check.find("if microphoneOnly").unwrap() < check.find("speechAuthorization(").unwrap());
    let status = body(&swift, "public func claudette_egui_speech_status(");
    assert!(status.contains("speechStatus(prepare: false)"));
    assert!(!status.contains("prepare: true"));
    assert!(body(&swift, "public func claudette_egui_speech_prepare(").contains("prepare: true"));
    // Both request calls sit behind `guard prepare, current == .notDetermined`.
    for (func, request) in [
        ("private func microphoneAuthorization(", "requestAccess"),
        ("private func speechAuthorization(", "requestAuthorization"),
    ] {
        let f = body(&swift, func);
        let guard = f.find("guard prepare").expect("prepare guard");
        let call = f.find(request).expect("request call");
        assert!(guard < call, "{request} not behind the prepare guard");
    }
    assert_eq!(swift.matches(".requestAccess(").count(), 1);
    assert_eq!(swift.matches(".requestAuthorization").count(), 1);
}

#[test]
fn voice_info_plist_carries_usage_strings() {
    let ours = include_str!("../../../native/Info.plist");
    for key in [
        "NSMicrophoneUsageDescription",
        "NSSpeechRecognitionUsageDescription",
    ] {
        assert!(ours.contains(key), "missing {key}");
    }
    assert!(ours.contains("Claudette uses the microphone for voice input in chat prompts."));
    assert!(ours.contains(
        "Claudette uses speech recognition to convert voice input into chat prompt text."
    ));
}

// --- Worker-side runner -----------------------------------------------------

#[test]
fn voice_run_start_streams_and_reports() {
    let fake = Fake::ready();
    let gate = engine::SessionGate::new();
    let (emit, log) = recorder();
    let outcome = engine::run_start(&fake, &gate, 4, Source::Mic, emit);
    assert!(matches!(outcome, engine::Outcome::Opened(_)));
    fake.feed(EngineEvent::Level(0.25));
    fake.feed(EngineEvent::Partial("hello".into()));
    fake.feed(EngineEvent::Final("hello world".into()));
    let log = log.lock().unwrap();
    assert!(matches!(log[0], VoiceUpdate::Started { generation: 4 }));
    assert!(matches!(&log[1], VoiceUpdate::Level { generation: 4, level } if *level == 0.25));
    assert!(matches!(&log[2], VoiceUpdate::Partial { generation: 4, text } if text == "hello"));
    assert!(matches!(&log[3], VoiceUpdate::Final { generation: 4, text } if text == "hello world"));
    assert_eq!(fake.counts().3, 0, "no stop without a click");
}

#[test]
fn voice_run_start_failure_reports_failed() {
    let mut fake = Fake::ready();
    fake.start_error = Some("No microphone input is available.".into());
    let (emit, log) = recorder();
    let outcome = engine::run_start(&fake, &engine::SessionGate::new(), 1, Source::Mic, emit);
    assert!(matches!(outcome, engine::Outcome::Failed(e) if e.contains("microphone")));
    let log = log.lock().unwrap();
    assert!(
        matches!(&log[..], [VoiceUpdate::Failed { generation: 1, message }] if message.contains("microphone"))
    );
}

#[test]
fn voice_stop_during_prepare_skips_stale_start() {
    // The user clicked stop while the permission prompt was up: after prepare()
    // returns, the cancelled generation must NOT start the shared engine.
    let fake = Fake::ready();
    let gate = engine::SessionGate::new();
    engine::run_stop(&fake, &gate, 2);
    let (emit, _log) = recorder();
    let outcome = engine::run_start(&fake, &gate, 2, Source::Mic, emit);
    assert_eq!(outcome, engine::Outcome::Cancelled);
    assert_eq!(fake.counts(), (1, 1, 0, 1));
    // An older stop does not stop a newer session.
    let fake = Fake::ready();
    let (emit, _log) = recorder();
    gate.latest.store(3, std::sync::atomic::Ordering::SeqCst);
    engine::run_start(&fake, &gate, 3, Source::Mic, emit);
    assert_eq!(fake.counts().2, 1);
    assert_eq!(fake.counts().3, 0);
    // And a stale stop for generation 2 must not stop generation 3.
    engine::run_stop(&fake, &gate, 2);
    assert_eq!(fake.counts().3, 0);
}

// --- Controller ---------------------------------------------------------------

fn start(c: &mut Controller, draft: &str, caret: Option<usize>) -> u64 {
    match c.toggle("cs", draft, caret) {
        Directive::Start { generation } => generation,
        other => panic!("expected Start, got {other:?}"),
    }
}

#[test]
fn voice_controller_idle_listening_transcribing_idle() {
    let mut c = Controller::default();
    let mut draft = String::from("Fix the");
    let g = start(&mut c, &draft, None);
    assert_eq!(c.phase(), &Phase::Listening { live: false });
    assert_eq!(c.indicator("cs"), Indicator::Starting);
    assert_eq!(c.indicator("other"), Indicator::Idle);
    c.started(g);
    assert_eq!(c.indicator("cs"), Indicator::Listening);
    c.partial(g, "login", &mut draft);
    assert_eq!(draft, "Fix the login");
    c.partial(g, "login bug", &mut draft);
    assert_eq!(draft, "Fix the login bug");
    assert_eq!(
        c.toggle("cs", &draft, None),
        Directive::Stop { generation: g }
    );
    assert_eq!(c.phase(), &Phase::Transcribing);
    assert_eq!(c.indicator("cs"), Indicator::Finishing);
    assert_eq!(c.toggle("cs", &draft, None), Directive::Wait);
    c.partial(g, "login bugs", &mut draft);
    c.finish(g, "login bugs.", &mut draft);
    assert_eq!(draft, "Fix the login bugs.");
    assert_eq!(c.phase(), &Phase::Idle);
    assert_eq!(c.session(), None);
}

#[test]
fn voice_controller_error_then_restart() {
    let mut c = Controller::default();
    let mut draft = String::new();
    let g = start(&mut c, &draft, None);
    c.partial(g, "half", &mut draft);
    assert_eq!(
        c.fail(g, "No speech detected."),
        Some("No speech detected.".into())
    );
    assert_eq!(c.phase(), &Phase::Error("No speech detected.".into()));
    assert_eq!(c.error(), Some("No speech detected."));
    assert_eq!(draft, "half", "dictated text survives a failure");
    // A second failure report for the same session is not toasted twice.
    assert_eq!(c.fail(g, "again"), None);
    let g2 = start(&mut c, &draft, None);
    assert!(g2 > g);
    assert_eq!(c.phase(), &Phase::Listening { live: false });
}

#[test]
fn voice_controller_ignores_stale_generations() {
    let mut c = Controller::default();
    let mut draft = String::new();
    let g = start(&mut c, &draft, None);
    c.toggle("cs", &draft, None);
    c.finish(g, "first", &mut draft);
    let g2 = start(&mut c, &draft, None);
    c.partial(g, "late", &mut draft);
    c.finish(g, "late", &mut draft);
    assert_eq!(c.fail(g, "late"), None);
    c.timeout(g);
    assert_eq!(draft, "first");
    assert_eq!(c.phase(), &Phase::Listening { live: false });
    c.partial(g2, "second", &mut draft);
    assert_eq!(draft, "first second");
}

#[test]
fn voice_controller_inserts_at_caret_with_spacing() {
    let mut c = Controller::default();
    let mut draft = String::from("héllo world");
    // Caret after "héllo" (char index 5, byte index 6).
    let g = start(&mut c, &draft, Some(5));
    c.partial(g, "big", &mut draft);
    assert_eq!(draft, "héllo big world");
    c.partial(g, "big wide", &mut draft);
    assert_eq!(draft, "héllo big wide world");
    c.partial(g, "", &mut draft);
    assert_eq!(draft, "héllo world");
    c.finish(g, "", &mut draft);
    assert_eq!(draft, "héllo world");
    // At the start of the draft before a word: trailing space only.
    let g = start(&mut c, &draft, Some(0));
    c.finish(g, " Say ", &mut draft);
    assert_eq!(draft, "Say héllo world");
}

#[test]
fn voice_controller_reanchors_after_user_edit() {
    let mut c = Controller::default();
    let mut draft = String::from("note:");
    let g = start(&mut c, &draft, None);
    c.partial(g, "one", &mut draft);
    assert_eq!(draft, "note: one");
    // The user rewrote the draft mid-dictation.
    draft = String::from("fresh");
    c.partial(g, "one two", &mut draft);
    assert_eq!(draft, "fresh one two");
    c.toggle("cs", &draft, None);
    c.timeout(g);
    assert_eq!(c.phase(), &Phase::Idle);
    assert_eq!(draft, "fresh one two");
}

// --- AppState wiring ----------------------------------------------------------

fn voice_cmds(s: &AppState) -> Vec<VoiceCmd> {
    s.outbox
        .iter()
        .filter_map(|c| match c {
            Command::Voice(v) => Some(v.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn voice_click_round_trip_through_app_state() {
    let mut s = AppState::default();
    s.composer("cs").text = "Hi".into();
    let toggle = || VoiceAction::Toggle {
        chat_session_id: "cs".into(),
        caret: None,
    };
    super::apply(&mut s, toggle());
    let cmds = voice_cmds(&s);
    let [
        VoiceCmd::Start {
            generation,
            source: Source::Mic,
            provider: super::Provider::System,
        },
    ] = cmds[..]
    else {
        panic!("expected one Start, got {cmds:?}");
    };
    super::apply_update(&mut s, VoiceUpdate::Started { generation });
    super::apply_update(
        &mut s,
        VoiceUpdate::Partial {
            generation,
            text: "there".into(),
        },
    );
    assert_eq!(s.composer("cs").text, "Hi there");
    super::apply(&mut s, toggle());
    assert!(
        matches!(voice_cmds(&s)[1], VoiceCmd::Stop { generation: g,provider:super::Provider::System } if g == generation)
    );
    super::apply_update(
        &mut s,
        VoiceUpdate::Final {
            generation,
            text: "there!".into(),
        },
    );
    assert_eq!(s.composer("cs").text, "Hi there!");
    assert_eq!(s.voice.indicator("cs"), Indicator::Idle);
}

#[test]
fn voice_failure_toasts_and_settles_in_error() {
    let mut s = AppState::default();
    super::apply(
        &mut s,
        VoiceAction::Toggle {
            chat_session_id: "cs".into(),
            caret: None,
        },
    );
    let generation = s.voice.controller.generation();
    assert!(s.toasts.is_empty());
    super::apply_update(
        &mut s,
        VoiceUpdate::Failed {
            generation,
            message: "Voice input is not available on Linux in this preview yet.".into(),
        },
    );
    assert!(!s.toasts.is_empty());
    assert!(matches!(s.voice.controller.phase(), Phase::Error(_)));
}

#[test]
fn voice_disabled_setting_blocks_start() {
    let mut s = AppState::default();
    s.settings
        .insert(PLATFORM_ENABLED_KEY.to_string(), "false".to_string());
    super::apply(
        &mut s,
        VoiceAction::Toggle {
            chat_session_id: "cs".into(),
            caret: None,
        },
    );
    assert!(voice_cmds(&s).is_empty());
    assert!(!s.toasts.is_empty());
    assert_eq!(s.voice.controller.phase(), &Phase::Idle);
}

#[cfg(not(any(windows, all(target_os = "macos", claudette_speech_bridge))))]
#[test]
fn voice_unsupported_engine_is_honest_and_inert() {
    let engine = super::unsupported::PlatformEngine::new();
    assert!(matches!(
        engine.availability(),
        Availability::Unavailable(_)
    ));
    let (emit, log) = recorder();
    engine::run_start(&engine, &engine::SessionGate::new(), 1, Source::Mic, emit);
    let log = log.lock().unwrap();
    assert!(
        matches!(&log[..], [VoiceUpdate::Failed { message, .. }] if message == super::unsupported::MESSAGE)
    );
}

#[test]
fn an_offline_or_unselected_provider_cannot_start_apple_speech() {
    for (k, v) in [
        ("voice:selected_provider", "voice-distil-whisper-candle"),
        ("voice:selected_provider", "future-provider"),
        ("voice:auto_provider", "false"),
    ] {
        let mut s = AppState::default();
        s.settings.insert(k.into(), v.into());
        super::apply(
            &mut s,
            VoiceAction::Toggle {
                chat_session_id: "cs".into(),
                caret: None,
            },
        );
        assert!(
            voice_cmds(&s).is_empty(),
            "unexpected system dictation for {k} = {v}"
        );
        assert_eq!(s.voice.indicator("cs"), Indicator::Idle);
        assert!(!s.toasts.is_empty());
    }
}

#[test]
fn shortcuts_never_request_permissions_and_use_only_an_authorized_engine() {
    let locked = Fake::new(
        Availability::NeedsPermission("Microphone".into()),
        Availability::Ready,
    );
    let err = engine::begin(&locked, Source::Shortcut, || true, noop_sink()).unwrap_err();
    assert!(err.contains("microphone"));
    assert_eq!(locked.counts(), (1, 0, 0, 0));
    let authorized = Fake::ready();
    assert_eq!(
        engine::begin(&authorized, Source::Shortcut, || true, noop_sink()),
        Ok(true)
    );
    assert_eq!(authorized.counts(), (1, 0, 1, 0));
    assert_eq!(
        engine::begin(&authorized, Source::Shortcut, || false, noop_sink()),
        Ok(false)
    );
    assert_eq!(authorized.counts(), (2, 0, 1, 0));
}

#[test]
fn offline_start_and_stop_stay_on_the_chosen_provider() {
    use super::{DISTIL_ENABLED_KEY, DISTIL_ID, Provider, SELECTED_KEY, SYSTEM_ID};
    let mut s = AppState::default();
    s.settings.insert(SELECTED_KEY.into(), DISTIL_ID.into());
    s.voice.model.installed = true;
    s.voice.model.worker = true;
    s.settings.insert(DISTIL_ENABLED_KEY.into(), "false".into());
    let click = || VoiceAction::Toggle {
        chat_session_id: "cs".into(),
        caret: None,
    };
    super::apply(&mut s, click());
    assert!(voice_cmds(&s).is_empty());
    s.settings.insert(DISTIL_ENABLED_KEY.into(), "true".into());
    s.voice.model.progress = Some(33);
    super::apply(&mut s, click());
    assert!(voice_cmds(&s).is_empty());
    s.voice.model.progress = None;
    super::apply(&mut s, click());
    assert!(matches!(
        voice_cmds(&s)[..],
        [VoiceCmd::Start {
            provider: Provider::Offline,
            generation: 1,
            source: Source::Mic
        }]
    ));
    super::apply_update(&mut s, VoiceUpdate::Started { generation: 1 });
    s.settings.insert(SELECTED_KEY.into(), SYSTEM_ID.into());
    super::apply(&mut s, VoiceAction::Model(super::model::Task::Remove));
    super::apply(&mut s, click());
    assert!(matches!(
        voice_cmds(&s)[1..],
        [VoiceCmd::Stop {
            provider: Provider::Offline,
            generation: 1
        }]
    ));
}

#[test]
fn voice_model_setup_is_explicit_and_ignores_duplicate_clicks() {
    use super::model::{State, Task};
    let mut s = AppState::default();
    s.voice.model.worker = true;
    assert!(voice_cmds(&s).is_empty());
    super::apply(&mut s, VoiceAction::Model(Task::Download));
    super::apply(&mut s, VoiceAction::Model(Task::Download));
    assert!(matches!(
        voice_cmds(&s)[..],
        [VoiceCmd::Model(Task::Download)]
    ));
    super::apply_update(
        &mut s,
        VoiceUpdate::Model(State {
            installed: true,
            worker: true,
            has_files: true,
            ..Default::default()
        }),
    );
    super::apply(&mut s, VoiceAction::Model(Task::Remove));
    assert!(matches!(
        voice_cmds(&s)[1..],
        [VoiceCmd::Model(Task::Remove)]
    ));
}

#[test]
fn transcript_replaces_selection_and_leaves_the_caret_after_the_insert() {
    let mut c = Controller::default();
    let mut draft = String::from("🦀oldé");
    let g = start(&mut c, &draft, Some(1));
    c.follow_selection("cs", 1..4);
    c.partial(g, "", &mut draft);
    assert_eq!(draft, "🦀oldé");
    c.partial(g, "café", &mut draft);
    assert_eq!(draft, "🦀 café é");
    assert_eq!(c.take_caret("other"), None);
    assert_eq!(c.take_caret("cs"), Some(7));
    c.follow_selection("cs", 7..7);
    c.finish(g, "café noir", &mut draft);
    assert_eq!(draft, "🦀 café noir é");
    assert_eq!(c.take_caret("cs"), Some(12));
    assert_eq!(c.take_caret("cs"), None);
    let g = start(&mut c, &draft, None);
    c.follow_selection("cs", 0..5);
    c.finish(g, "", &mut draft);
    assert_eq!(draft, "🦀 café noir é");
    assert_eq!(c.take_caret("cs"), None);
}

#[test]
fn offline_mic_opens_model_setup_without_recording_or_downloading() {
    use super::{DISTIL_ID, SELECTED_KEY};
    let mut s = AppState::default();
    s.settings.insert(SELECTED_KEY.into(), DISTIL_ID.into());
    s.voice.model.worker = true;
    s.composer("cs").text = "unsent".into();
    super::apply(
        &mut s,
        VoiceAction::Toggle {
            chat_session_id: "cs".into(),
            caret: None,
        },
    );
    assert!(voice_cmds(&s).is_empty());
    assert_eq!(s.view, crate::state::View::Settings);
    assert_eq!(s.settings_ui.section, "plugins");
    assert!(s.settings_ui.system.plugins.expanded.contains(DISTIL_ID));
    assert!(s.settings_ui.system.plugins.focus_download);
    assert_eq!(s.composer("cs").text, "unsent");
}

#[test]
fn an_installed_offline_model_is_used_when_nothing_is_selected() {
    let mut s = AppState::default();
    s.voice.model.worker = true;
    s.voice.model.installed = true;
    assert_eq!(super::provider(&s), Ok(super::Provider::Offline));
    s.settings
        .insert(PLATFORM_ENABLED_KEY.to_string(), "false".to_string());
    assert_eq!(super::provider(&s), Ok(super::Provider::Offline));
    s.voice.model.installed = false;
    assert_eq!(
        super::provider(&s),
        Err(crate::i18n::t("modals", "voice_no_enabled_provider"))
    );
}
