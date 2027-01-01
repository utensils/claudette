//! Settings > Relay re-reads the teams when it opens (#1570): the relay does
//! not tell this device of a team made on another one of the account.

use std::time::Duration;

use super::client::wait_until;
use super::control::{device, root, wait_for};
use super::fake::FakePhoenix;
use super::teams::enable_teams;
use crate::device_identity::SecretStore;
use crate::relay::control::RelayPhase;

fn listings(phoenix: &FakePhoenix) -> usize {
    let st = phoenix.relay.lock();
    st.frames.iter().filter(|f| f[3] == "team_list").count()
}

#[tokio::test]
async fn a_running_client_reads_the_teams_again() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let a = root(&phoenix, "a1a1a1a100001570").await;
    wait_until(|| listings(&phoenix) > 0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = listings(&phoenix);
    a.control.refresh_teams();
    wait_until(|| listings(&phoenix) > before).await;
    a.control.shutdown().await;
}

/// Neither a client that is not started nor the relay or the keychain is
/// touched, with the relay off or before its client runs.
#[tokio::test]
async fn nothing_is_started_for_it() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let a = device(&phoenix, "a2a2a2a200001570", "Studio Mac");
    for phase in [RelayPhase::NotStarted, RelayPhase::Off] {
        if phase == RelayPhase::Off {
            a.control.set_enabled(false).await.unwrap();
        }
        a.control.refresh_teams();
        tokio::time::sleep(Duration::from_millis(200)).await;
        wait_for(&a.control, "the phase", |s| s.phase == phase).await;
        assert_eq!(phoenix.relay.lock().discovery_fetches, 0);
        let key =
            crate::relay::identities::origin_account(&a.identity_account, &phoenix.relay.origin);
        assert!(a.store.get(&key).unwrap().is_none());
    }
}
