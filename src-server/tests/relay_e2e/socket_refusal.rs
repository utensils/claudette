//! The real relay refuses a socket over and over (#1169). The client reads
//! the refusal code from the real upgrade response, says so, and connects
//! by itself with the same enrolment once the relay accepts it again.

use std::sync::atomic::{AtomicBool, Ordering};

use claudette::relay::channels::ConnectionState;
use claudette::relay::encoding::b64;
use claudette::relay::http::{HttpBackend, HttpRequest, HttpResponse};

use super::*;

/// Real HTTP, but while `on`, socket nonces are swapped for ones the relay
/// never issued, so it answers every upgrade with `nonce_invalid`.
struct WrongNonces {
    real: ReqwestBackend,
    on: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl HttpBackend for WrongNonces {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        let swap = self.on.load(Ordering::SeqCst) && request.url.ends_with("/socket/nonce");
        let mut response = self.real.send(request).await?;
        if swap && response.status == 200 {
            let mut body: Value = serde_json::from_slice(&response.body).unwrap();
            body["nonce"] = json!(b64(&[7; 32]));
            response.body = serde_json::to_vec(&body).unwrap();
        }
        Ok(response)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_socket_the_relay_keeps_refusing_is_retried_slowly_until_it_works() {
    let env = env();
    let device = Device::new("refused", &env.origin);
    let first = sign_in_root(&env, &device, "E2E Refused").await;
    let account = first.own_account();
    first.shutdown().await;

    let wrong = Arc::new(AtomicBool::new(true));
    let mut deps = device.deps();
    deps.channels.refused_retry = Duration::from_secs(3);
    deps.http = Arc::new(WrongNonces {
        real: ReqwestBackend::new().unwrap(),
        on: Arc::clone(&wrong),
    });
    let client = RelayClient::start(
        RelaySettings {
            origin: env.origin.clone(),
        },
        deps,
    )
    .await
    .expect("client starts");
    client.connect().await.unwrap();

    let mut state = client.connection_state().await.expect("a socket task");
    let refused = tokio::time::timeout(
        // Ten attempts, at most 2 s apart with this suite's backoff.
        Duration::from_secs(60),
        state.wait_for(|s| matches!(s, ConnectionState::Refused { .. })),
    )
    .await
    .expect("the client slows down")
    .unwrap()
    .clone();
    assert!(
        matches!(&refused, ConnectionState::Refused { code, .. } if code == "nonce_invalid"),
        "{refused:?}"
    );
    assert_eq!(client.own_account(), account, "still enrolled");

    wrong.store(false, Ordering::SeqCst);
    client.wait_ready(WAIT).await.expect("connects by itself");
    client.shutdown().await;
}
