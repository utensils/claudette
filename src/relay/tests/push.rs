//! Push registration and the host's wake requests (§13; #1132).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::client::{ready_host_a, wait_until};
use super::fake::FakePhoenix;
use crate::relay::error::{ErrorCode, RelayError, RemoteError};
use crate::relay::push::{
    ApnsEnvironment, PushPlatform, PushRegistration, WakeReason, WakeSink, WakeThrottle,
    run_wake_watcher, wake_reason,
};

const APNS_TOKEN: &str = "abababababababababababababababababababababababababababababababab";

fn prompt(tool: &str) -> Value {
    json!({"event": "agent-permission-prompt",
           "payload": {"workspace_id": "w", "chat_session_id": "c", "tool_use_id": "t",
                       "tool_name": tool, "input": {"question": "Secret plan?"}}})
}

async fn push_phoenix(push: bool) -> FakePhoenix {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().discovery["features"]["push"] = json!(push);
    phoenix
}

fn pushes(phoenix: &FakePhoenix, event: &str) -> Vec<Value> {
    phoenix
        .relay
        .lock()
        .pushes
        .iter()
        .filter(|(_, e, _)| e == event)
        .map(|(_, _, p)| p.clone())
        .collect()
}

// ---- What triggers a wake ----

#[test]
fn a_question_a_plan_and_a_tool_approval_each_need_the_user() {
    assert_eq!(
        wake_reason(&prompt("AskUserQuestion")),
        Some(WakeReason::Question)
    );
    assert_eq!(wake_reason(&prompt("ExitPlanMode")), Some(WakeReason::Plan));
    assert_eq!(wake_reason(&prompt("Bash")), Some(WakeReason::Approval));
    assert_eq!(
        wake_reason(&prompt("item/commandExecution/requestApproval")),
        Some(WakeReason::Approval)
    );
}

#[test]
fn other_events_do_not() {
    for event in [
        json!({"event": "agent-stream", "payload": {"tool_name": "AskUserQuestion"}}),
        json!({"event": "workspaces-changed", "payload": {}}),
        json!({"payload": {"tool_name": "ExitPlanMode"}}),
        json!("agent-permission-prompt"),
    ] {
        assert_eq!(wake_reason(&event), None, "{event}");
    }
}

#[test]
fn the_throttle_allows_one_request_per_interval() {
    let start = tokio::time::Instant::now();
    let mut t = WakeThrottle::new(Duration::from_secs(60));
    assert!(t.allow(start));
    assert!(!t.allow(start + Duration::from_secs(59)));
    assert!(t.allow(start + Duration::from_secs(60)));
}

// ---- Registration payloads ----

#[test]
fn registrations_carry_platform_token_and_environment_only() {
    let apns =
        PushRegistration::new(PushPlatform::Apns(ApnsEnvironment::Sandbox), APNS_TOKEN).unwrap();
    assert_eq!(
        apns.payload(),
        json!({"platform": "apns", "token": APNS_TOKEN, "environment": "sandbox"})
    );
    let fcm = PushRegistration::parse("fcm", "fcm:APA91b-token_0123456789", None).unwrap();
    assert_eq!(
        fcm.payload(),
        json!({"platform": "fcm", "token": "fcm:APA91b-token_0123456789"})
    );
    assert!(
        !format!("{apns:?}").contains(APNS_TOKEN),
        "Debug prints the token"
    );
}

#[test]
fn malformed_tokens_and_platforms_are_refused_before_the_relay() {
    let long = "a".repeat(4097);
    for token in [
        "short",
        "with spaces in it here",
        "emoji🙂🙂🙂🙂🙂🙂🙂🙂",
        long.as_str(),
    ] {
        assert!(
            PushRegistration::parse("apns", token, None).is_err(),
            "{token}"
        );
    }
    assert!(PushRegistration::parse("webpush", APNS_TOKEN, None).is_err());
    assert!(PushRegistration::parse("apns", APNS_TOKEN, Some("staging")).is_err());
}

// ---- Against the fake relay ----

#[tokio::test]
async fn register_unregister_and_wake_go_to_the_relay() {
    let phoenix = push_phoenix(true).await;
    let (a, _account) = ready_host_a(&phoenix, "push-a").await;
    assert!(a.client.push_enabled());

    let reg = PushRegistration::parse("apns", APNS_TOKEN, Some("production")).unwrap();
    a.client.register_push(&reg).await.unwrap();
    a.client.unregister_push().await.unwrap();
    a.client.request_wake().await.unwrap();

    assert_eq!(
        pushes(&phoenix, "push_register"),
        vec![
            json!({"platform": "apns", "token": APNS_TOKEN, "environment": "production"}),
            json!({"platform": null}),
        ]
    );
    // The wake request carries nothing at all.
    assert_eq!(pushes(&phoenix, "push_wake"), vec![json!({})]);
    a.client.close().await;
}

#[tokio::test]
async fn without_push_on_the_relay_nothing_is_sent() {
    let phoenix = push_phoenix(false).await;
    let (a, _account) = ready_host_a(&phoenix, "push-off").await;
    assert!(!a.client.push_enabled());

    let reg = PushRegistration::parse("apns", APNS_TOKEN, None).unwrap();
    assert!(matches!(
        a.client.register_push(&reg).await,
        Err(RelayError::FeatureDisabled("push"))
    ));
    assert!(matches!(
        a.client.request_wake().await,
        Err(RelayError::FeatureDisabled("push"))
    ));
    assert!(pushes(&phoenix, "push_register").is_empty());
    assert!(pushes(&phoenix, "push_wake").is_empty());
    a.client.close().await;
}

// ---- The host's watcher ----

#[derive(Default)]
struct Recorder {
    enabled: AtomicBool,
    /// `push_enabled` calls: one per prompt the watcher has looked at.
    checks: AtomicUsize,
    /// `request_wake` calls.
    wakes: AtomicUsize,
    /// Answers for the next `request_wake` calls; `Ok` once empty.
    answers: Mutex<VecDeque<RelayError>>,
}

#[async_trait::async_trait]
impl WakeSink for Recorder {
    fn push_enabled(&self) -> bool {
        self.checks.fetch_add(1, Ordering::SeqCst);
        self.enabled.load(Ordering::SeqCst)
    }

    async fn request_wake(&self) -> Result<(), RelayError> {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        match self.answers.lock().unwrap().pop_front() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Recorder {
    fn on() -> Arc<Self> {
        let sink = Arc::new(Self::default());
        sink.enabled.store(true, Ordering::SeqCst);
        sink
    }

    fn checks(&self) -> usize {
        self.checks.load(Ordering::SeqCst)
    }

    fn wakes(&self) -> usize {
        self.wakes.load(Ordering::SeqCst)
    }
}

/// Wait until the watcher has looked at `n` prompts in all (it checks
/// `push_enabled` once per prompt, after the event filter), so what it did
/// with them is final.
async fn looked_at(sink: &Recorder, n: usize) {
    wait_until(|| sink.checks() >= n).await;
    assert_eq!(sink.checks(), n);
}

fn rate_limited() -> RelayError {
    RelayError::Remote(RemoteError {
        status: None,
        code: ErrorCode::RateLimited,
        message: "slow down".into(),
        retry_after: None,
    })
}

#[tokio::test]
async fn the_watcher_wakes_for_a_question_a_plan_and_an_approval() {
    for tool in ["AskUserQuestion", "ExitPlanMode", "Bash"] {
        let sink = Recorder::on();
        let (tx, rx) = broadcast::channel(16);
        let _w = run_wake_watcher(sink.clone(), rx, Duration::ZERO);
        tx.send(prompt(tool)).unwrap();
        wait_until(|| sink.wakes() == 1).await;
    }
}

#[tokio::test]
async fn the_watcher_ignores_other_events_and_a_relay_without_push() {
    let sink = Arc::new(Recorder::default());
    let (tx, rx) = broadcast::channel(16);
    let _w = run_wake_watcher(sink.clone(), rx, Duration::ZERO);

    // Push off on the relay: a prompt asks for nothing.
    tx.send(prompt("AskUserQuestion")).unwrap();
    looked_at(&sink, 1).await;
    assert_eq!(sink.wakes(), 0);

    // Push on: other events are not even looked at, and ask for nothing.
    // The prompt after them shows they were handled (events are in order).
    sink.enabled.store(true, Ordering::SeqCst);
    tx.send(json!({"event": "agent-stream", "payload": {}}))
        .unwrap();
    tx.send(prompt("AskUserQuestion")).unwrap();
    looked_at(&sink, 2).await;
    wait_until(|| sink.wakes() == 1).await;
}

#[tokio::test]
async fn the_watcher_coalesces_a_burst_of_prompts() {
    let sink = Recorder::on();
    let (tx, rx) = broadcast::channel(16);
    let _w = run_wake_watcher(sink.clone(), rx, Duration::from_secs(60));
    for tool in ["AskUserQuestion", "ExitPlanMode", "Bash"] {
        tx.send(prompt(tool)).unwrap();
    }
    looked_at(&sink, 3).await;
    assert_eq!(sink.wakes(), 1);
}

#[tokio::test]
async fn a_failed_wake_does_not_use_up_the_interval_but_a_rate_limited_one_does() {
    let sink = Recorder::on();
    sink.answers
        .lock()
        .unwrap()
        .extend([RelayError::NotConnected, rate_limited()]);
    let (tx, rx) = broadcast::channel(16);
    let _w = run_wake_watcher(sink.clone(), rx, Duration::from_secs(60));

    // The socket was down: the next prompt tries again.
    tx.send(prompt("AskUserQuestion")).unwrap();
    looked_at(&sink, 1).await;
    wait_until(|| sink.wakes() == 1).await;
    // The relay says over its limit: that counts, like a sent wake.
    tx.send(prompt("AskUserQuestion")).unwrap();
    looked_at(&sink, 2).await;
    wait_until(|| sink.wakes() == 2).await;
    tx.send(prompt("AskUserQuestion")).unwrap();
    looked_at(&sink, 3).await;
    assert_eq!(sink.wakes(), 2);
}

#[tokio::test]
async fn the_watcher_stops_when_dropped() {
    let sink = Recorder::on();
    let (tx, rx) = broadcast::channel(16);
    drop(run_wake_watcher(sink.clone(), rx, Duration::ZERO));
    // Aborted: the receiver goes away with the task.
    wait_until(|| tx.receiver_count() == 0).await;
    assert!(tx.send(prompt("AskUserQuestion")).is_err());
    assert_eq!(sink.checks(), 0);
    assert_eq!(sink.wakes(), 0);
}

#[tokio::test]
async fn a_host_wake_through_the_real_client_reaches_the_relay_with_no_content() {
    let phoenix = push_phoenix(true).await;
    let (a, _account) = ready_host_a(&phoenix, "push-host").await;
    let super::client::Device { _dir, client, .. } = a;
    let client = Arc::new(client);
    let (tx, rx) = broadcast::channel(16);
    let _w = run_wake_watcher(client.clone(), rx, Duration::from_secs(60));

    tx.send(prompt("AskUserQuestion")).unwrap();
    wait_until(|| !pushes(&phoenix, "push_wake").is_empty()).await;
    // Nothing of the prompt (its question, ids, tool) reaches the relay.
    assert_eq!(pushes(&phoenix, "push_wake"), vec![json!({})]);
    client.close().await;
}
