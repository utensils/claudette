//! Shared pieces of the phase 3 end-to-end tests (#1285): the `EXPECT`
//! guards, the secrets the run must never print, desktops that go offline
//! and come back, documents, and what a compromised relay can do to its
//! own database and mailbox storage.
//!
//! Page ids, page URLs and link keys are secrets (D83), and the plaintext
//! markers stand for the page content the relay must never see. Item ids
//! are not secrets under D83; the tests keep them out of the output too,
//! as a precaution. The tests record each value with [`secret`] or
//! [`page_secret`], and `scripts/relay-e2e.sh` fails the run if any of them
//! appears in the test output (page secrets: in the relay's log too). No
//! assertion here formats one; SQL is keyed by account or device id, never
//! by an item or page id, because `psql` echoes a failing statement.

use std::io::Write;
use std::sync::Once;

use claudette::documents::received::{ReceivedDocument, ReceivedStore, root_beside};
use claudette::documents::store::DocumentStore;
use claudette::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};
use claudette::relay::share::{DocumentReceived, ShareTarget, Shared};
use claudette::relay::teams::InviteLink;

use super::*;

/// `true` when the relay offers what a test needs. When it does not, the
/// test is skipped, unless the script set `expect_var` to `1` (this
/// checkout's relay with the feature on): then a missing feature fails.
pub(super) fn offered(available: bool, expect_var: &str, what: &str) -> bool {
    if available {
        return true;
    }
    assert!(
        std::env::var(expect_var).as_deref() != Ok("1"),
        "{expect_var}=1 but the relay does not offer {what}"
    );
    eprintln!("{what} is off at this relay: skipped");
    false
}

/// The mailbox and teams are both on (what sharing through a team needs).
pub(super) fn mailbox_and_teams(client: &RelayClient) -> bool {
    let f = &client.discovery().expect("discovery").features;
    offered(
        f.mailbox && f.teams,
        "RELAY_E2E_EXPECT_MAILBOX",
        "the mailbox and teams",
    )
}

fn append_secret(var: &str, value: &str) {
    assert!(!value.is_empty() && !value.contains('\n'));
    let path = std::env::var(var)
        .unwrap_or_else(|_| panic!("{var} is not set: run this suite with `make relay-e2e`"));
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("secrets file");
    writeln!(f, "{value}").expect("secrets file");
}

/// A value that must not appear in the test output.
pub(super) fn secret(value: &str) {
    append_secret("RELAY_E2E_SECRETS", value);
}

/// A page id, link key or page URL: neither in the test output nor in the
/// relay's log (§22.1: the relay never logs a page id).
pub(super) fn page_secret(value: &str) {
    secret(value);
    append_secret("RELAY_E2E_PAGE_SECRETS", value);
}

/// Start a device's client again from its data directory (after
/// `shutdown`), subscribed to received documents before it connects, so
/// no arrival is missed.
pub(super) async fn start_receiving(
    device: &Device,
) -> (RelayClient, broadcast::Receiver<DocumentReceived>) {
    let client = device.client().await;
    let received = client.received_documents();
    client.connect().await.unwrap();
    client
        .wait_ready(WAIT)
        .await
        .expect("the device joins its topics");
    (client, received)
}

/// Enrol another desktop of `approver`'s account and connect it.
pub(super) async fn another_desktop(approver: &RelayClient, device: &Device) -> RelayClient {
    let client = device.client().await;
    enrol(approver, &client, DeviceKind::Desktop, device.name, false).await;
    client.connect().await.unwrap();
    client
        .wait_ready(WAIT)
        .await
        .expect("the desktop joins its topics");
    client
}

/// A team of `owner`'s and the link to join it.
pub(super) async fn team_with_link(owner: &RelayClient, name: &str) -> (Uuid, InviteLink) {
    let team = owner.create_team(name).await.unwrap();
    let invite = owner
        .create_link_invite(team, Some(Role::Viewer))
        .await
        .unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    (team, link)
}

/// `joiner` redeems the link, pinning the inviter by its fingerprint.
pub(super) async fn join(joiner: &RelayClient, link: &InviteLink) {
    assert!(
        joiner
            .redeem_invite_link(link)
            .await
            .unwrap()
            .inviter_verified
    );
}

/// Wait until `client` has pinned `account` (first use, through a team).
pub(super) async fn wait_pinned(client: &RelayClient, account: Uuid) {
    let deadline = Instant::now() + WAIT;
    while client.pin(account).unwrap().is_none() {
        assert!(Instant::now() < deadline, "the teammate was never pinned");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(super) fn documents_root(device: &Device) -> PathBuf {
    device.dir.path().join("documents")
}

/// A new local document on `device`; its id.
pub(super) fn create_document(device: &Device, title: &str, html: &str) -> String {
    let db = Database::open(&device.db_path()).unwrap();
    DocumentStore::new(&db, documents_root(device))
        .create(
            &NewDocument {
                title: Some(title.into()),
                html: html.into(),
                ..Default::default()
            },
            &WriteOrigin {
                source: WriteSource::Cli,
                author: DocumentAuthor::default(),
            },
        )
        .unwrap()
        .document
        .id
}

/// Create a document on `device` and share its first version.
pub(super) async fn share_new(
    client: &RelayClient,
    device: &Device,
    title: &str,
    html: &str,
    target: ShareTarget,
    expires_in_seconds: Option<u64>,
) -> Shared {
    let doc = create_document(device, title, html);
    client
        .share_document(
            &device.db_path(),
            &documents_root(device),
            &doc,
            None,
            target,
            expires_in_seconds,
        )
        .await
        .expect("share")
}

/// Wait for the next received document and return its title.
pub(super) async fn next_received(
    device: &Device,
    rx: &mut broadcast::Receiver<DocumentReceived>,
    what: &str,
) -> String {
    let notice = tokio::time::timeout(WAIT, rx.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
        .unwrap();
    received(device)
        .into_iter()
        .find(|d| d.id == notice.id)
        .expect("the notice names a stored document")
        .title
}

/// Every document received on `device`.
pub(super) fn received(device: &Device) -> Vec<ReceivedDocument> {
    let db_path = device.db_path();
    let db = Database::open(&db_path).unwrap();
    ReceivedStore::new(&db, root_beside(&db_path))
        .list()
        .unwrap()
}

fn device_hex(device_id: &str) -> String {
    hex::encode(device_id_bytes(device_id))
}

/// The newest item `sender` posted that the relay still stores, as a
/// subquery: the tests tamper with it without ever naming its id.
fn newest_item(sender: Uuid) -> String {
    format!(
        "(SELECT id FROM mailbox_items WHERE sender_account_id = '{sender}' \
         ORDER BY created_at DESC, id DESC LIMIT 1)"
    )
}

/// Record the ids of every item `sender` has stored on the relay.
pub(super) async fn record_items(env: &Env, sender: Uuid) {
    let ids = psql(
        env,
        &format!("SELECT id FROM mailbox_items WHERE sender_account_id = '{sender}'"),
    )
    .await;
    for id in ids.lines().filter(|l| !l.is_empty()) {
        secret(id);
        secret(&id.replace('-', ""));
    }
}

/// `(deliveries, fetches)`: the relay's deliveries from `sender`'s items to
/// the `recipient` device, and the most times any of them was fetched.
pub(super) async fn deliveries(env: &Env, sender: Uuid, recipient: &str) -> (u64, u64) {
    let row = psql(
        env,
        &format!(
            "SELECT count(*) || ',' || coalesce(max(d.fetch_count), 0) \
             FROM mailbox_deliveries d JOIN mailbox_items i ON i.id = d.item_id \
             WHERE i.sender_account_id = '{sender}' AND d.device_id = '\\x{}'",
            device_hex(recipient)
        ),
    )
    .await;
    let (n, fetches) = row.split_once(',').expect("count,fetches");
    (n.parse().unwrap(), fetches.parse().unwrap())
}

/// The recipient count in the signed header of `sender`'s newest item.
pub(super) async fn newest_item_recipients(env: &Env, sender: Uuid) -> u64 {
    psql(
        env,
        &format!(
            "SELECT recipients FROM mailbox_items WHERE id = {}",
            newest_item(sender)
        ),
    )
    .await
    .parse()
    .unwrap()
}

/// A compromised relay rewrites the body of `sender`'s newest item in its
/// mailbox storage: one ciphertext byte flipped in the file the relay
/// serves (`RELAY_MAILBOX_DIR`, this run's throwaway directory).
pub(super) async fn rewrite_newest_body(env: &Env, sender: Uuid) {
    let key = psql(
        env,
        &format!(
            "SELECT storage_key FROM mailbox_items WHERE id = {}",
            newest_item(sender)
        ),
    )
    .await;
    assert_eq!(key.len(), 36, "one stored item");
    let dir = std::env::var("RELAY_E2E_MAILBOX_DIR")
        .expect("RELAY_E2E_MAILBOX_DIR is not set: run this suite with `make relay-e2e`");
    let path = PathBuf::from(dir).join(&key[34..]).join(&key);
    let mut body = std::fs::read(&path).expect("the relay stored the body on disk");
    let mid = body.len() / 2;
    body[mid] ^= 0x01;
    std::fs::write(&path, body).unwrap();
}

/// A compromised relay rewrites the signed header of `sender`'s newest
/// item in its database: one byte of `expires_at` (it extends or shortens
/// the item's life), leaving the signature as the sender made it.
pub(super) async fn rewrite_newest_header(env: &Env, sender: Uuid) {
    // prefix 32, origin str16, item_id 16, content_kind 1,
    // sender_account_id 16, sender_device_id 32, created_at 8, then
    // expires_at 8: its last byte (§21.2).
    let at = 32 + 2 + env.origin.as_str().len() + 16 + 1 + 16 + 32 + 8 + 7;
    assert_eq!(
        psql(
            env,
            &format!(
                "UPDATE mailbox_items SET header = set_byte(header, {at}, get_byte(header, {at}) # 1) \
                 WHERE id = {} RETURNING 1",
                newest_item(sender)
            ),
        )
        .await,
        "1",
        "one header rewritten"
    );
}

/// A compromised relay replaces `recipient`'s key wrap of `sender`'s
/// newest item with 80 zero bytes. The recipient cannot open it (§21.9
/// step 6). Its ephemeral key is all zeros, which §4.1 refuses as
/// non-contributory, but this does not prove that check: the relay cannot
/// forge a wrap that would open without it, so the wrap fails step 6 either
/// way. `negative_zero_ephemeral_wrap_is_rejected` in
/// `src/relay/mailbox/tests/vectors.rs` pins the check.
pub(super) async fn replace_newest_wrap(env: &Env, sender: Uuid, recipient: &str) {
    assert_eq!(
        psql(
            env,
            &format!(
                "UPDATE mailbox_deliveries SET wrap = decode(repeat('00', 80), 'hex') \
                 WHERE device_id = '\\x{}' AND item_id = {} RETURNING 1",
                device_hex(recipient),
                newest_item(sender)
            ),
        )
        .await,
        "1",
        "one wrap replaced"
    );
}

/// The §21.9 step of every mailbox item a client in this process dropped,
/// in order, since [`watch_drops`] was first called.
static DROPPED_STEPS: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Records the `step` of each "mailbox: dropped an item" event
/// (`src/relay/share/incoming.rs`) and nothing else. It prints nothing.
struct DropSteps;

#[derive(Default)]
struct DropEvent {
    dropped: bool,
    step: Option<u8>,
}

impl tracing::field::Visit for DropEvent {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "step" {
            self.step = u8::try_from(value).ok();
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.dropped = format!("{value:?}") == "mailbox: dropped an item";
        }
    }
}

impl tracing::Subscriber for DropSteps {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target() == "claudette::relay"
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut seen = DropEvent::default();
        event.record(&mut seen);
        if let (true, Some(step)) = (seen.dropped, seen.step) {
            DROPPED_STEPS.lock().unwrap().push(step);
        }
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// Start recording the step of every dropped mailbox item, and return a
/// mark for [`dropped_steps_since`]. The drop is logged without an item or
/// device id, and by every client in this process, so a test that reads
/// the steps must have one receiving client running and no other test
/// beside it (`scripts/relay-e2e.sh` runs with `--test-threads=1`).
pub(super) fn watch_drops() -> usize {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        tracing::subscriber::set_global_default(DropSteps)
            .expect("no other tracing subscriber in the e2e suite");
    });
    DROPPED_STEPS.lock().unwrap().len()
}

/// The steps of the items dropped since `mark`, oldest first.
pub(super) fn dropped_steps_since(mark: usize) -> Vec<u8> {
    DROPPED_STEPS.lock().unwrap()[mark..].to_vec()
}

/// The table a [`save_log`] copy lives in.
fn saved_log_table(account_id: Uuid) -> String {
    format!("e2e_saved_log_{}", account_id.simple())
}

/// Copy `account_id`'s device log aside in the relay's database.
pub(super) async fn save_log(env: &Env, account_id: Uuid) {
    psql(
        env,
        &format!(
            "CREATE TABLE {} AS SELECT * FROM device_log_entries WHERE account_id = '{account_id}'",
            saved_log_table(account_id)
        ),
    )
    .await;
}

/// Put back the log [`save_log`] copied, as a relay that stops lying would.
pub(super) async fn restore_log(env: &Env, account_id: Uuid) {
    let saved = saved_log_table(account_id);
    psql(
        env,
        &format!(
            "BEGIN; DELETE FROM device_log_entries WHERE account_id = '{account_id}'; \
             INSERT INTO device_log_entries SELECT * FROM {saved}; DROP TABLE {saved}; COMMIT"
        ),
    )
    .await;
}

/// Key substitution of a whole account, as a compromised relay database
/// could do it: replace `account_id`'s log with one rooted at an attacker's
/// key, one entry longer than `pinned_head`, so a device fetching from its
/// pinned head sees a changed log, not a shorter one (§6.7).
pub(super) async fn rewrite_root(env: &Env, account_id: Uuid, pinned_head: u64) {
    let forger = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "forger").unwrap();
    let mut forged = vec![
        root_entry(
            &forger,
            account_id,
            DeviceKind::Desktop,
            "desktop",
            claudette::relay::encoding::now_ms(),
        )
        .unwrap(),
    ];
    while (forged.len() as u64) <= pinned_head + 1 {
        let extra = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "extra").unwrap();
        let p = extra.public_identity();
        let prev = forged.last().unwrap();
        forged.push(
            DeviceRecord {
                account_id,
                seq: forged.len() as u64,
                prev_hash: prev.hash(),
                created_at: claudette::relay::encoding::now_ms(),
                signer: forger.public_identity().ed25519_public,
                subject: p.ed25519_public,
                body: RecordBody::Add {
                    x25519_pub: p.x25519_public,
                    binding_sig: p.binding_signature,
                    kind: DeviceKind::Server,
                    name: "e2e-host".into(),
                },
            }
            .sign(&forger),
        );
    }
    psql(
        env,
        &format!("DELETE FROM device_log_entries WHERE account_id = '{account_id}'"),
    )
    .await;
    for entry in &forged {
        insert_log_entry(env, account_id, entry).await;
    }
}
