//! Public pages and private links against the fake relay (#1283): what
//! the upload carries (D81) and never carries (the link key, D83),
//! republishing in place only with the pasted link (D85), revision
//! reconciliation, unpublish and expiry, limits checked before upload,
//! pages off, and that no page id, link or key reaches a log, an event or
//! an error.

use std::path::PathBuf;

use serde_json::json;

use super::client::{Device, ready_host_a};
use super::fake::FakePhoenix;
use super::fake_pages::enable_pages;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::documents::store::DocumentStore;
use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};
use crate::relay::RelayError;
use crate::relay::control::RelayUiError;
use crate::relay::encoding::b64;
use crate::relay::http::Secret;
use crate::relay::mailbox::{
    LinkKey, PageId, PageMode, PageUpload, open_link, parse_private_link, private_link_url,
};
use crate::relay::pages::outgoing::{self, PagesContext, PagesError, PublishMode, RelayReadable};
use crate::relay::signaling::RelayEvent;

const CONTENT: &str = "http://localhost:4999";
const SECRET_WS: &str = "SECRET-WS-name";
const SECRET_REPO: &str = "SECRET-REPO-name";

struct Fx {
    phoenix: FakePhoenix,
    device: Device,
    db_path: PathBuf,
    root: PathBuf,
    doc: String,
}

impl Fx {
    fn ctx(&self) -> PagesContext<'_> {
        PagesContext {
            db_path: &self.db_path,
            documents_root: &self.root,
        }
    }

    fn client(&self) -> &crate::relay::RelayClient {
        &self.device.client
    }

    fn uploads(&self) -> Vec<Vec<u8>> {
        self.phoenix
            .relay
            .lock()
            .pages_fake
            .uploads
            .iter()
            .map(|(_, b)| b.clone())
            .collect()
    }

    fn content_origin(&self) -> crate::relay::encoding::RelayOrigin {
        crate::relay::encoding::RelayOrigin::parse(CONTENT).unwrap()
    }

    /// Version `n + 1` of the document.
    fn new_version(&self, html: &str) -> u32 {
        let db = Database::open(&self.db_path).unwrap();
        let store = DocumentStore::new(&db, self.root.clone());
        let current = store.get(&self.doc).unwrap().current_version;
        store
            .replace(&self.doc, current, html, None, &origin())
            .unwrap()
            .version
            .number
    }

    /// The exported HTML of a version, as the page should carry it.
    fn exported(&self, version: u32) -> Vec<u8> {
        let db = Database::open(&self.db_path).unwrap();
        DocumentStore::new(&db, self.root.clone())
            .export_html_without_resources(&self.doc, Some(version))
            .unwrap()
            .html
            .into_bytes()
    }
}

fn origin() -> WriteOrigin {
    WriteOrigin {
        source: WriteSource::Cli,
        author: DocumentAuthor {
            harness: Some("claude_code".into()),
            workspace_id: Some("w-secret".into()),
            repository_id: None,
            chat_session_id: None,
            chat_message_id: None,
        },
    }
}

async fn fixture(name: &str) -> Fx {
    fixture_with(name, |_| {}).await
}

/// A fixture whose relay's discovery is changed by `f` before the client
/// starts (the client reads discovery once, at start).
async fn fixture_with(name: &str, f: impl FnOnce(&mut super::fake::FakeState)) -> Fx {
    let phoenix = FakePhoenix::start().await;
    enable_pages(&mut phoenix.relay.lock(), CONTENT);
    f(&mut phoenix.relay.lock());
    let (device, _account) = ready_host_a(&phoenix, name).await;
    let dir = device._dir.path().to_path_buf();
    let db_path = dir.join("claudette.db");
    let root = dir.join("documents");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&make_repo("r-secret", "/tmp/secret-repo", SECRET_REPO))
        .unwrap();
    db.insert_workspace(&make_workspace("w-secret", "r-secret", SECRET_WS))
        .unwrap();
    let doc = DocumentStore::new(&db, root.clone())
        .create(
            &NewDocument {
                title: Some("Quarterly plan".into()),
                html:
                    "<html><head><title>Plan</title></head><body><p>Version one</p></body></html>"
                        .into(),
                description: Some("about SECRET-WS-name".into()),
                tags: vec!["internal".into()],
                change_summary: None,
            },
            &origin(),
        )
        .unwrap()
        .document
        .id;
    Fx {
        phoenix,
        device,
        db_path,
        root,
        doc,
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn public() -> PublishMode {
    PublishMode::Public(RelayReadable::confirmed_by_user())
}

/// The private link's key never reaches the relay: not raw, not as
/// base64url, not as the fragment, on publish or on a republish in place.
/// The upload is the exported HTML sealed under that key and nothing else
/// (D81).
#[tokio::test]
async fn the_upload_never_carries_the_link_key() {
    let fx = fixture("pages-key").await;
    let published = outgoing::publish(
        fx.client(),
        &fx.ctx(),
        &fx.doc,
        None,
        PublishMode::PrivateLink,
        None,
    )
    .await
    .unwrap();
    let link = published.link.expose().to_string();
    let (page_id, key) = parse_private_link(&fx.content_origin(), &link).unwrap();
    assert_eq!(published.page.mode, "private_link");
    assert!(
        published.page.url.is_none(),
        "a private link's address is not kept"
    );

    let v2 = fx.new_version("<html><head></head><body><p>Version two</p></body></html>");
    let republished = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &published.page.id,
        None,
        Some(&link),
        None,
        None,
    )
    .await
    .unwrap();
    assert!(republished.link.is_none() && republished.replaces.is_none());
    assert_eq!(republished.page.revision, 2);
    assert_eq!(republished.page.document_version, v2);

    let uploads = fx.uploads();
    assert_eq!(uploads.len(), 2);
    let key_b64 = b64(key.as_bytes());
    let fragment = key.fragment();
    for (upload, version) in uploads.iter().zip([1, v2]) {
        assert!(!contains(upload, key.as_bytes()), "raw key in the upload");
        assert!(!contains(upload, key_b64.as_bytes()), "key in the upload");
        assert!(
            !contains(upload, fragment.as_bytes()),
            "fragment in the upload"
        );
        assert!(!contains(upload, b"#v=1"), "a link in the upload");
        let parsed = PageUpload::parse(upload).unwrap();
        parsed.verify().unwrap();
        assert_eq!(parsed.op.page_id, page_id);
        assert_eq!(parsed.op.mode, PageMode::PrivateLink);
        // The same key opens both revisions: links already handed out
        // keep working.
        let html = open_link(&key, &page_id, &parsed.content).unwrap();
        assert_eq!(html.as_slice(), fx.exported(version).as_slice());
    }
    // Nothing stored locally holds the key or the link.
    let db_bytes = std::fs::read(&fx.db_path).unwrap();
    assert!(!contains(&db_bytes, key_b64.as_bytes()));
    assert!(!contains(&db_bytes, key.as_bytes()));
    fx.client().close().await;
}

/// A public page carries the document's HTML with the meta policy (D10)
/// and nothing else: no workspace, repository, harness, description, tag
/// or local document id (D81).
#[tokio::test]
async fn a_public_page_carries_only_the_exported_html() {
    let fx = fixture("pages-public").await;
    let published = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    let uploads = fx.uploads();
    let parsed = PageUpload::parse(&uploads[0]).unwrap();
    assert_eq!(parsed.op.mode, PageMode::Public);
    assert_eq!(parsed.content, fx.exported(1));
    let text = String::from_utf8(parsed.content.clone()).unwrap();
    assert!(text.contains("Content-Security-Policy"));
    for leak in [
        SECRET_WS,
        SECRET_REPO,
        "claude_code",
        "internal",
        &fx.doc,
        "w-secret",
    ] {
        assert!(
            !contains(&uploads[0], leak.as_bytes()),
            "{leak} reached the relay"
        );
    }
    // The URL is built from the validated content origin, not taken from
    // the relay's answer.
    let url = published.page.url.as_ref().unwrap().expose().to_string();
    assert!(url.starts_with(&format!("{CONTENT}/p/")));
    assert_eq!(published.link.expose(), url);
    assert_eq!(url, format!("{CONTENT}/p/{}", parsed.op.page_id.to_b64()));
    // The expiry defaults to 7 days.
    let days = (parsed.op.expires_at - parsed.op.issued_at) / 86_400_000;
    assert_eq!(days, 7);
    fx.client().close().await;
}

/// The element a local export inlines a version's block resources in.
const RESOURCES_ELEMENT: &str = "data-claudette-block-resources";
/// A line of the workspace file the table blocks below read.
const EXCERPT: &str = "EXCERPT-ROW-9241";

impl Fx {
    /// Point the fixture's workspace at a folder holding a file with
    /// [`EXCERPT`]. Keep the folder while versions are written.
    fn workspace_files(&self) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        std::fs::write(
            dir.path().join("data/latency.csv"),
            format!("day,p50\n{EXCERPT},120\n"),
        )
        .unwrap();
        Database::open(&self.db_path)
            .unwrap()
            .update_workspace_status(
                "w-secret",
                &crate::model::WorkspaceStatus::Active,
                dir.path().to_str(),
            )
            .unwrap();
        dir
    }

    /// A new version whose table block reads that file, so the version has
    /// a resources sidecar. Checks that the local export inlines it.
    fn new_version_with_resources(&self, note: &str) -> u32 {
        let version = self.new_version(&format!(
            r#"<html><head></head><body><p>{note}</p><cd-table data='{{"columns":[{{"key":"day"}},{{"key":"p50"}}],"source":"data/latency.csv"}}'></cd-table></body></html>"#
        ));
        let db = Database::open(&self.db_path).unwrap();
        let local = DocumentStore::new(&db, self.root.clone())
            .export_html(&self.doc, Some(version))
            .unwrap()
            .html;
        assert!(
            local.contains(RESOURCES_ELEMENT) && local.contains(EXCERPT),
            "the local export keeps the version's resources"
        );
        version
    }
}

fn assert_html_only(fx: &Fx, content: &[u8], version: u32) {
    assert!(
        !contains(content, RESOURCES_ELEMENT.as_bytes()),
        "the resources element left the machine"
    );
    assert!(
        !contains(content, EXCERPT.as_bytes()),
        "a workspace file excerpt left the machine"
    );
    assert!(contains(content, b"<cd-table"), "the block itself stays");
    assert_eq!(content, fx.exported(version).as_slice());
}

/// D96: a public page is the version's HTML only. The block resources a
/// local export inlines (workspace file excerpts and images, #1220) stay
/// on the machine, on publish and on republish.
#[tokio::test]
async fn a_public_page_carries_no_block_resources() {
    let fx = fixture("pages-resources-public").await;
    let _files = fx.workspace_files();
    let v2 = fx.new_version_with_resources("two");
    let published = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    let v3 = fx.new_version_with_resources("three");
    outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &published.page.id,
        None,
        None,
        Some(RelayReadable::confirmed_by_user()),
        None,
    )
    .await
    .unwrap();

    let uploads = fx.uploads();
    assert_eq!(uploads.len(), 2);
    for (upload, version) in uploads.iter().zip([v2, v3]) {
        assert!(!contains(upload, EXCERPT.as_bytes()));
        let parsed = PageUpload::parse(upload).unwrap();
        assert_eq!(parsed.op.mode, PageMode::Public);
        assert_html_only(&fx, &parsed.content, version);
    }
    fx.client().close().await;
}

/// D96 for a private link: the plaintext sealed under the link key holds
/// no block resources either, on publish, on a republish in place and on
/// a republish that makes a new link.
#[tokio::test]
async fn a_private_link_seals_no_block_resources() {
    let fx = fixture("pages-resources-private").await;
    let _files = fx.workspace_files();
    let v2 = fx.new_version_with_resources("two");
    let published = outgoing::publish(
        fx.client(),
        &fx.ctx(),
        &fx.doc,
        None,
        PublishMode::PrivateLink,
        None,
    )
    .await
    .unwrap();
    let link = published.link.expose().to_string();
    let v3 = fx.new_version_with_resources("three");
    outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &published.page.id,
        None,
        Some(&link),
        None,
        None,
    )
    .await
    .unwrap();
    let v4 = fx.new_version_with_resources("four");
    let replaced = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &published.page.id,
        None,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let new_link = replaced.link.expect("a new link").expose().to_string();

    let uploads = fx.uploads();
    assert_eq!(uploads.len(), 3);
    for (upload, (link, version)) in uploads
        .iter()
        .zip([(&link, v2), (&link, v3), (&new_link, v4)])
    {
        let (page_id, key) = parse_private_link(&fx.content_origin(), link).unwrap();
        let parsed = PageUpload::parse(upload).unwrap();
        assert_eq!(parsed.op.mode, PageMode::PrivateLink);
        let plain = open_link(&key, &page_id, &parsed.content).unwrap();
        assert_html_only(&fx, &plain, version);
    }
    fx.client().close().await;
}

/// Republishing a private link without the pasted link makes a new link
/// and names the old page, which stays live (D85). A link to another page,
/// or with the wrong key, is refused before anything is uploaded.
#[tokio::test]
async fn private_links_are_republished_in_place_only_with_the_pasted_link() {
    let fx = fixture("pages-d85").await;
    let first = outgoing::publish(
        fx.client(),
        &fx.ctx(),
        &fx.doc,
        None,
        PublishMode::PrivateLink,
        None,
    )
    .await
    .unwrap();
    fx.new_version("<p>two</p>");

    // A link to another page.
    let other = private_link_url(
        &fx.content_origin(),
        &PageId::generate(),
        &LinkKey::generate(),
    )
    .unwrap();
    let e = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &first.page.id,
        None,
        Some(&other),
        None,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PagesError::LinkMismatch);
    // This page with the wrong key.
    let (page_id, _) = parse_private_link(&fx.content_origin(), first.link.expose()).unwrap();
    let wrong = private_link_url(&fx.content_origin(), &page_id, &LinkKey::generate()).unwrap();
    let e = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &first.page.id,
        None,
        Some(&wrong),
        None,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PagesError::LinkKeyWrong);
    // Garbage.
    let e = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &first.page.id,
        None,
        Some("nope"),
        None,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PagesError::LinkMismatch);
    assert_eq!(fx.uploads().len(), 1, "nothing uploaded for a refused link");

    // No link: a new page, and the old one named but still live.
    let r = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &first.page.id,
        None,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(r.replaces.as_deref(), Some(first.page.id.as_str()));
    let new_link = r.link.unwrap();
    assert_ne!(new_link.expose(), first.link.expose());
    assert_eq!(r.page.revision, 1);
    assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 2);
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert!(listed.available && listed.synced);
    assert_eq!(listed.pages.len(), 2);

    // The old one is unpublished only when the person asks.
    outgoing::unpublish(fx.client(), &fx.ctx(), &first.page.id)
        .await
        .unwrap();
    assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 1);
    fx.client().close().await;
}

/// Only a newer version is republished (D80); a taken-down page is not
/// republished; another device's republish is reconciled through the
/// relay's list.
#[tokio::test]
async fn republish_needs_a_newer_version_and_follows_other_devices() {
    let fx = fixture("pages-republish").await;
    let p = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    let e = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &p.page.id,
        None,
        None,
        Some(RelayReadable::confirmed_by_user()),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PagesError::NotNewer);
    // New content for a public page needs the confirmation again.
    fx.new_version("<p>unconfirmed</p>");
    let e = outgoing::republish(fx.client(), &fx.ctx(), &p.page.id, None, None, None, None)
        .await
        .unwrap_err();
    assert_eq!(e, PagesError::ConfirmationRequired);
    assert_eq!(fx.uploads().len(), 1);

    // Another device of the account republished: the stored revision is
    // stale, the relay answers 409, and the app catches up once.
    fx.phoenix
        .relay
        .lock()
        .pages_fake
        .pages
        .values_mut()
        .for_each(|p| p.revision = 3);
    fx.new_version("<p>two</p>");
    let r = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &p.page.id,
        None,
        None,
        Some(RelayReadable::confirmed_by_user()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(r.page.revision, 4);

    // Taken down by the operator: listed as such, never republished.
    fx.phoenix
        .relay
        .lock()
        .pages_fake
        .pages
        .values_mut()
        .for_each(|p| p.taken_down = true);
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert_eq!(listed.pages[0].state, "taken_down");
    fx.new_version("<p>three</p>");
    let e = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &p.page.id,
        None,
        None,
        Some(RelayReadable::confirmed_by_user()),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PagesError::TakenDown);
    fx.client().close().await;
}

/// Unpublish removes the page from the relay and the local list. A page
/// that expired, or that another device unpublished, is forgotten.
#[tokio::test]
async fn unpublish_and_expiry_forget_the_page() {
    let fx = fixture("pages-unpublish").await;
    let a = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    let b = outgoing::publish(
        fx.client(),
        &fx.ctx(),
        &fx.doc,
        None,
        PublishMode::PrivateLink,
        Some(60),
    )
    .await
    .unwrap();
    outgoing::unpublish(fx.client(), &fx.ctx(), &a.page.id)
        .await
        .unwrap();
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert_eq!(listed.pages.len(), 1);
    assert_eq!(listed.pages[0].id, b.page.id);
    assert_eq!(
        outgoing::unpublish(fx.client(), &fx.ctx(), &a.page.id)
            .await
            .unwrap_err(),
        PagesError::UnknownPage
    );

    // The relay's clock passes b's expiry: the list drops it.
    fx.phoenix.relay.lock().pages_fake.now_ms = u64::MAX;
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert!(listed.pages.is_empty());
    let db = Database::open(&fx.db_path).unwrap();
    let account = fx.client().own_account().unwrap().to_string();
    assert!(
        db.relay_pages_list(fx.client().origin().as_str(), &account)
            .unwrap()
            .is_empty()
    );
    fx.client().close().await;
}

/// A list entry the client cannot read fails the whole list: no page is
/// taken for gone, and an unpublish that has to consult the list does not
/// report success for a page that may still be live.
#[tokio::test]
async fn an_unreadable_list_entry_forgets_nothing() {
    let fx = fixture("pages-unreadable").await;
    let p = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    fx.phoenix.relay.lock().pages_fake.list_state_override = Some("suspended");
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert!(listed.available && !listed.synced);
    assert_eq!(listed.pages.len(), 1);
    // A stale revision sends unpublish down the list path.
    fx.phoenix
        .relay
        .lock()
        .pages_fake
        .pages
        .values_mut()
        .for_each(|p| p.revision = 5);
    let e = outgoing::unpublish(fx.client(), &fx.ctx(), &p.page.id)
        .await
        .unwrap_err();
    assert_eq!(e.code(), "protocol_error");
    assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 1);
    assert_eq!(
        outgoing::list(fx.client(), &fx.ctx())
            .await
            .unwrap()
            .pages
            .len(),
        1
    );
    fx.client().close().await;
}

fn rows(fx: &Fx) -> Vec<crate::db::RelayPageRow> {
    Database::open(&fx.db_path)
        .unwrap()
        .relay_pages_list(
            fx.client().origin().as_str(),
            &fx.client().own_account().unwrap().to_string(),
        )
        .unwrap()
}

/// A publish without a usable answer (a lost answer, a malformed one, a
/// `5xx`) is sent again, byte for byte, once; the relay's idempotent `200`
/// makes it live (§22.5).
#[tokio::test]
async fn a_publish_without_a_usable_answer_is_resent_once() {
    let fx = fixture("pages-resend").await;
    let cases: [fn(&mut super::fake_pages::PagesFake); 3] = [
        |f| f.drop_answers = 1,
        |f| f.answer_override = Some(b"{\"revision\": 9}".to_vec()),
        |f| f.fail_next.push_back((503, "unavailable")),
    ];
    for (i, case) in cases.into_iter().enumerate() {
        case(&mut fx.phoenix.relay.lock().pages_fake);
        let before = fx.uploads().len();
        let p = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
            .await
            .unwrap();
        assert_eq!(p.page.state, "live", "case {i}");
        let uploads = fx.uploads();
        assert_eq!(
            uploads.len(),
            before + 2,
            "case {i}: the publish and its resend"
        );
        assert_eq!(
            uploads[before],
            uploads[before + 1],
            "case {i}: identical bytes"
        );
        let row = rows(&fx).into_iter().find(|r| r.id == p.page.id).unwrap();
        assert_eq!(row.state, crate::db::RelayPageState::Live, "case {i}");
    }
    assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 3);
    fx.client().close().await;
}

/// Still no usable answer after the resend: the app tries to take the page
/// down. Confirmed gone, the row goes; otherwise it stays `pending` ("may
/// be live: unpublish") and the next list promotes it once the relay
/// lists it.
#[tokio::test]
async fn a_publish_never_confirmed_stays_pending_until_the_relay_says() {
    let fx = fixture("pages-pending").await;
    // Refused twice with a 5xx: nothing stored, but the clean-up's
    // `not_found` proves nothing (the relay may still be processing the
    // first request): the row stays pending until its window passes.
    fx.phoenix
        .relay
        .lock()
        .pages_fake
        .fail_next
        .extend([(503, "unavailable"), (502, "bad_gateway")]);
    let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap_err();
    assert_eq!(e, PagesError::PublishUnconfirmed);
    assert_eq!(fx.uploads().len(), 3, "publish, resend, clean-up unpublish");
    let kept = rows(&fx);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, crate::db::RelayPageState::Pending);
    Database::open(&fx.db_path)
        .unwrap()
        .relay_page_delete(&kept[0].id)
        .unwrap();

    // Stored, every answer lost, the clean-up's too: pending, and kept
    // by a list while its publish could still arrive.
    fx.phoenix.relay.lock().pages_fake.drop_answers = 3;
    let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap_err();
    assert_eq!(e, PagesError::PublishUnconfirmed);
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert_eq!(listed.pages.len(), 1);
    assert_eq!(listed.pages[0].state, "pending");
    Database::open(&fx.db_path)
        .unwrap()
        .relay_page_delete(&listed.pages[0].id)
        .unwrap();

    // Stored, both answers lost, the clean-up refused with a 5xx: the page
    // is live on the relay and its row pending.
    {
        let mut st = fx.phoenix.relay.lock();
        st.pages_fake.drop_answers = 2;
        st.pages_fake.fail_unpublish = Some((503, "unavailable"));
    }
    let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap_err();
    assert_eq!(e, PagesError::PublishUnconfirmed);
    assert_eq!(e.code(), "publish_unconfirmed");
    assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 1);
    let pending = rows(&fx);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, crate::db::RelayPageState::Pending);
    // A pending page cannot be republished, only unpublished.
    fx.new_version("<p>two</p>");
    let e = outgoing::republish(
        fx.client(),
        &fx.ctx(),
        &pending[0].id,
        None,
        None,
        Some(RelayReadable::confirmed_by_user()),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PagesError::PublishUnconfirmed);

    // The relay lists it: live.
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert_eq!(listed.pages.len(), 1);
    assert_eq!(listed.pages[0].state, "live");
    assert_eq!(rows(&fx)[0].state, crate::db::RelayPageState::Live);
    fx.client().close().await;
}

/// The first answer is lost (the page is live), and the resend is refused
/// outright: with `clock_skew` (the relay checks the skew before its
/// identical-retry rule) or `429`. Neither says the page is not live, so
/// the row is forgotten only once the clean-up unpublish is confirmed:
/// never a live page without its row.
#[tokio::test]
async fn a_refused_resend_never_forgets_a_live_page() {
    let fx = fixture("pages-refused-resend").await;
    for (status, code) in [(400, "clock_skew"), (429, "rate_limited")] {
        {
            let mut st = fx.phoenix.relay.lock();
            let next = st.pages_fake.uploads.len();
            st.pages_fake.drop_answers = 1;
            st.pages_fake.fail_at.insert(next + 1, (status, code));
        }
        let before = fx.uploads().len();
        let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
            .await
            .unwrap_err();
        assert_eq!(e.code(), code);
        assert_eq!(
            fx.uploads().len(),
            before + 3,
            "{code}: publish, resend, clean-up"
        );
        assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 0, "{code}");
        assert!(rows(&fx).is_empty(), "{code}");
    }

    // The clean-up refused too: the page is live and its row pending.
    {
        let mut st = fx.phoenix.relay.lock();
        let next = st.pages_fake.uploads.len();
        st.pages_fake.drop_answers = 1;
        st.pages_fake.fail_at.insert(next + 1, (400, "clock_skew"));
        st.pages_fake.fail_unpublish = Some((429, "rate_limited"));
    }
    let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap_err();
    assert_eq!(e, PagesError::PublishUnconfirmed);
    assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 1);
    let kept = rows(&fx);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, crate::db::RelayPageState::Pending);
    // It can still be unpublished.
    outgoing::unpublish(fx.client(), &fx.ctx(), &kept[0].id)
        .await
        .unwrap();
    assert_eq!(fx.phoenix.relay.lock().pages_fake.live(), 0);
    assert!(rows(&fx).is_empty());
    fx.client().close().await;
}

/// A pending row the relay does not list is kept while its publish could
/// still arrive (its `issued_at` within the skew), then dropped.
#[tokio::test]
async fn an_unlisted_pending_row_is_dropped_once_its_window_has_passed() {
    let fx = fixture("pages-pending-window").await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let db = Database::open(&fx.db_path).unwrap();
    for (id, issued_at) in [("fresh", now), ("stale", now - 10 * 60 * 1000)] {
        db.relay_page_insert(&crate::db::RelayPageRow {
            id: id.into(),
            relay_origin: fx.client().origin().as_str().to_string(),
            account_id: fx.client().own_account().unwrap().to_string(),
            page_id: PageId::generate(),
            mode: PageMode::Public,
            document_id: fx.doc.clone(),
            document_version: 1,
            revision: 1,
            expires_at: now + 24 * 3600 * 1000,
            issued_at,
            state: crate::db::RelayPageState::Pending,
        })
        .unwrap();
    }
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert!(listed.synced);
    let ids: Vec<&str> = listed.pages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["fresh"]);
    assert_eq!(listed.pages[0].state, "pending");
    fx.client().close().await;
}

/// A list whose answer from the relay predates a publish never forgets
/// that publish: only rows read before the list was fetched are checked
/// against it.
#[tokio::test]
async fn a_list_racing_a_publish_keeps_the_new_page() {
    let fx = fixture("pages-race").await;
    let gate = std::sync::Arc::new(super::fake_pages::ListGate::default());
    fx.phoenix.relay.lock().pages_fake.list_gate = Some(gate.clone());
    let ctx = fx.ctx();
    let (listed, published) = tokio::join!(outgoing::list(fx.client(), &ctx), async {
        // The relay has answered the list (with no pages) but the answer
        // is not back yet.
        gate.arrived.notified().await;
        let p = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None).await;
        gate.release.notify_one();
        p
    });
    let published = published.unwrap();
    assert!(listed.unwrap().synced);
    let kept = rows(&fx);
    assert_eq!(
        kept.len(),
        1,
        "the list forgot the page published meanwhile"
    );
    assert_eq!(kept[0].id, published.page.id);
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert_eq!(listed.pages.len(), 1);
    fx.client().close().await;
}

/// A refresh refused with a code that quotes a page id: the id reaches
/// neither the log (the 401 is logged by status) nor the error (the code
/// becomes `http_<status>`).
#[tokio::test(flavor = "current_thread")]
async fn a_page_id_in_a_refresh_error_code_goes_nowhere() {
    let logs = super::teams::Captured::default();
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let fx = fixture("pages-refresh").await;
    let p = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    let page_id = rows(&fx)[0].page_id.to_b64();

    // A 401: the pair is discarded and the device key gets new tokens.
    {
        let mut st = fx.phoenix.relay.lock();
        st.refresh_error = Some((401, format!("refresh_reused {page_id}")));
        st.expire_access_tokens();
    }
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert!(listed.synced);

    // A 500: the error comes back as a page error.
    {
        let mut st = fx.phoenix.relay.lock();
        st.refresh_error = Some((500, format!("oops {page_id}")));
        st.expire_access_tokens();
    }
    let e = outgoing::unpublish(fx.client(), &fx.ctx(), &p.page.id)
        .await
        .unwrap_err();
    assert_eq!(e.code(), "http_500");
    let texts = [
        e.to_string(),
        format!("{e:?}"),
        serde_json::to_string(&RelayUiError::from(e.clone())).unwrap(),
    ];
    fx.client().close().await;

    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("http_401"),
        "the refused refresh was not logged"
    );
    assert!(!logs.contains(&page_id), "a page id reached the logs");
    for t in &texts {
        assert!(!t.contains(&page_id), "a page id reached: {t}");
    }
}

/// Limits from discovery are checked before anything is sealed or sent.
#[tokio::test]
async fn limits_are_checked_before_upload() {
    let fx = fixture_with("pages-limits", |st| {
        st.discovery["limits"]["page_max_bytes"] = json!(64);
        st.discovery["limits"]["page_max_expiry_seconds"] = json!(3600);
    })
    .await;
    let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap_err();
    assert_eq!(e, PagesError::TooLarge);
    for bad in [7200, 0] {
        let e = outgoing::publish(
            fx.client(),
            &fx.ctx(),
            &fx.doc,
            None,
            PublishMode::PrivateLink,
            Some(bad),
        )
        .await
        .unwrap_err();
        assert_eq!(e, PagesError::Expiry);
    }
    assert!(fx.uploads().is_empty());
    fx.client().close().await;

    let fx = fixture_with("pages-live-cap", |st| {
        st.discovery["limits"]["account_live_pages"] = json!(1);
    })
    .await;
    outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap_err();
    assert_eq!(e, PagesError::TooManyPages);
    assert_eq!(fx.uploads().len(), 1);
    fx.client().close().await;
}

/// Pages off, or a content origin the app cannot use: nothing is sent and
/// the list says so, still listing what was published before (§3.2)
/// without asking the relay.
#[tokio::test]
async fn pages_off_sends_nothing() {
    let relay_host_origin = |st: &mut super::fake::FakeState| {
        // The relay's own host on another port.
        st.discovery["pages"]["content_origin"] = json!("http://127.0.0.1:1");
    };
    type Setup = Box<dyn FnOnce(&mut super::fake::FakeState)>;
    let cases: Vec<(&str, Setup)> = vec![
        (
            "pages-off-flag",
            Box::new(|st| st.discovery["features"]["pages"] = json!(false)),
        ),
        (
            "pages-off-same-host",
            Box::new(move |st| relay_host_origin(st)),
        ),
        (
            "pages-off-http",
            Box::new(|st| {
                st.discovery["pages"]["content_origin"] = json!("http://pages.example.net")
            }),
        ),
        (
            "pages-off-missing",
            Box::new(|st| {
                st.discovery.as_object_mut().unwrap().remove("pages");
            }),
        ),
    ];
    for (name, f) in cases {
        let fx = fixture_with(name, f).await;
        assert!(fx.client().pages_config().is_none(), "{name}");
        // A page published while pages were on.
        let row = crate::db::RelayPageRow {
            id: "local-1".into(),
            relay_origin: fx.client().origin().as_str().into(),
            account_id: fx.client().own_account().unwrap().to_string(),
            page_id: PageId::generate(),
            mode: PageMode::Public,
            document_id: fx.doc.clone(),
            document_version: 1,
            revision: 1,
            expires_at: u64::MAX / 4,
            issued_at: 0,
            state: crate::db::RelayPageState::Live,
        };
        Database::open(&fx.db_path)
            .unwrap()
            .relay_page_insert(&row)
            .unwrap();
        let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
        assert!(!listed.available && !listed.synced, "{name}");
        assert_eq!(listed.pages.len(), 1);
        assert_eq!(
            listed.pages[0].document_title.as_deref(),
            Some("Quarterly plan")
        );
        assert!(listed.pages[0].url.is_none());
        let e = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
            .await
            .unwrap_err();
        assert_eq!(e, PagesError::PagesOff, "{name}");
        let e = outgoing::unpublish(fx.client(), &fx.ctx(), "local-1")
            .await
            .unwrap_err();
        assert_eq!(e, PagesError::PagesOff);
        {
            let st = fx.phoenix.relay.lock();
            assert_eq!(st.pages_fake.list_calls, 0, "{name}");
            assert!(st.pages_fake.uploads.is_empty(), "{name}");
        }
        fx.client().close().await;
    }
}

/// Everything that can go wrong, against a relay that echoes page ids and
/// content into its errors: no page id, link, fragment or key appears in
/// the logs (every level), in any error's text or `Debug`, in a UI error,
/// in the client's events, or in any view's `Debug`.
#[tokio::test(flavor = "current_thread")]
async fn no_page_id_or_link_reaches_logs_events_or_errors() {
    let logs = super::teams::Captured::default();
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let fx = fixture("pages-logs").await;
    let mut events = fx.client().events();
    let mut secrets: Vec<String> = Vec::new();
    let mut errors: Vec<PagesError> = Vec::new();
    let mut debug: Vec<String> = Vec::new();

    let private = outgoing::publish(
        fx.client(),
        &fx.ctx(),
        &fx.doc,
        None,
        PublishMode::PrivateLink,
        None,
    )
    .await
    .unwrap();
    let public_page = outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
        .await
        .unwrap();
    let link = private.link.expose().to_string();
    let (pid, key) = parse_private_link(&fx.content_origin(), &link).unwrap();
    let public_url = public_page.link.expose().to_string();
    let public_id = public_url.rsplit('/').next().unwrap().to_string();
    secrets.extend([
        link.clone(),
        pid.to_b64(),
        b64(key.as_bytes()),
        key.fragment().to_string(),
        public_url.clone(),
        public_id.clone(),
    ]);
    debug.push(format!("{private:?}"));
    debug.push(format!("{public_page:?}"));

    // A hostile relay echoing the page id into every error.
    fx.phoenix.relay.lock().pages_fake.echo_secrets = true;
    fx.new_version("<p>two</p>");
    for (status, code) in [
        (409, "revision_conflict"),
        (404, "not_found"),
        (413, "page_too_large"),
        (400, "invalid_request"),
        (429, "rate_limited"),
        (410, "page_taken_down"),
    ] {
        fx.phoenix
            .relay
            .lock()
            .pages_fake
            .fail_next
            .extend([(status, code), (status, code)]);
        let e = outgoing::republish(
            fx.client(),
            &fx.ctx(),
            &public_page.page.id,
            None,
            None,
            Some(RelayReadable::confirmed_by_user()),
            None,
        )
        .await;
        if let Err(e) = e {
            errors.push(e);
        }
        fx.phoenix.relay.lock().pages_fake.fail_next.clear();
    }
    // Unpublish refused.
    fx.phoenix
        .relay
        .lock()
        .pages_fake
        .fail_next
        .push_back((429, "rate_limited"));
    errors.push(
        outgoing::unpublish(fx.client(), &fx.ctx(), &private.page.id)
            .await
            .unwrap_err(),
    );
    // A malformed answer that quotes the page id.
    fx.phoenix.relay.lock().pages_fake.answer_override =
        Some(format!("{{\"url\": \"{public_url}\", \"revision\": \"{public_id}\"}}").into_bytes());
    // Then the resend is refused with a 5xx, echoing it too.
    fx.phoenix
        .relay
        .lock()
        .pages_fake
        .fail_next
        .push_back((500, "internal"));
    errors.push(
        outgoing::publish(fx.client(), &fx.ctx(), &fx.doc, None, public(), None)
            .await
            .unwrap_err(),
    );
    // Wrong pasted links, and an unreachable relay.
    errors.push(
        outgoing::republish(
            fx.client(),
            &fx.ctx(),
            &private.page.id,
            None,
            Some(&format!("{link}x")),
            None,
            None,
        )
        .await
        .unwrap_err(),
    );
    fx.phoenix.relay.lock().unreachable = true;
    errors.push(
        outgoing::republish(
            fx.client(),
            &fx.ctx(),
            &private.page.id,
            None,
            Some(&link),
            None,
            None,
        )
        .await
        .unwrap_err(),
    );
    errors.push(
        outgoing::unpublish(fx.client(), &fx.ctx(), &public_page.page.id)
            .await
            .unwrap_err(),
    );
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    assert!(!listed.synced);
    fx.phoenix.relay.lock().unreachable = false;
    fx.phoenix.relay.lock().pages_fake.echo_secrets = false;
    let listed = outgoing::list(fx.client(), &fx.ctx()).await.unwrap();
    debug.push(format!("{listed:?}"));
    for p in &listed.pages {
        debug.push(format!("{p:?}"));
    }
    let remote = fx.client().pages_on_relay().await.unwrap();
    debug.push(format!("{remote:?}"));
    let rows = Database::open(&fx.db_path)
        .unwrap()
        .relay_pages_list(
            fx.client().origin().as_str(),
            &fx.client().own_account().unwrap().to_string(),
        )
        .unwrap();
    debug.push(format!("{rows:?}"));
    debug.push(format!("{:?}", Secret::new(link.clone())));

    assert!(errors.len() >= 8, "{} errors", errors.len());
    let mut texts: Vec<String> = Vec::new();
    for e in &errors {
        texts.push(e.to_string());
        texts.push(format!("{e:?}"));
        texts.push(e.code());
        let ui = RelayUiError::from(e.clone());
        texts.push(serde_json::to_string(&ui).unwrap());
    }
    // Relay errors from the page calls themselves.
    fx.phoenix.relay.lock().pages_fake.echo_secrets = true;
    fx.phoenix
        .relay
        .lock()
        .pages_fake
        .fail_next
        .push_back((500, "internal"));
    let raw: RelayError = fx
        .client()
        .page_operation(crate::relay::pages::PageRequest {
            op: crate::relay::mailbox::PageOpKind::Unpublish,
            page_id: pid,
            mode: PageMode::PrivateLink,
            revision: 1,
            expires_in_ms: 0,
            content: &[],
        })
        .await
        .unwrap_err();
    texts.push(raw.to_string());
    texts.push(format!("{raw:?}"));
    texts.push(serde_json::to_string(&RelayUiError::from(raw)).unwrap());

    let mut seen_events = Vec::new();
    while let Ok(ev) = events.try_recv() {
        seen_events.push(format!("{ev:?}"));
    }
    let _: Option<RelayEvent> = None;
    fx.client().close().await;

    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(!logs.is_empty(), "the capture saw no logs at all");
    for secret in &secrets {
        assert!(
            !logs.contains(secret.as_str()),
            "a page secret reached the logs"
        );
        for t in texts.iter().chain(&debug).chain(&seen_events) {
            assert!(!t.contains(secret.as_str()), "a page secret reached: {t}");
        }
    }
}

/// Only the page commands and the control's page wrappers reach the
/// outgoing page operations, however they are imported; the CLI's IPC and
/// the remote host have no page arm at all (D79). A source scan of every
/// crate, in the core crate so CI runs it.
#[test]
fn only_the_page_commands_reach_outgoing_pages() {
    use std::path::Path;

    fn files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let skip = path
                .file_name()
                .is_some_and(|n| n == "node_modules" || n == "target" || n == "ui");
            if path.is_dir() && !skip {
                files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// Whether `text` names the page operations: by path, or inside a
    /// braced import of `pages` (`pages::{outgoing}`, `pages::{self, ..}`).
    fn reaches_pages(text: &str) -> Option<&'static str> {
        for needle in [
            "::outgoing",
            "outgoing::",
            "page_publish(",
            "page_republish(",
            // The `RelayControl` page methods, which a dispatch arm would
            // call (`page_publish(` and `page_republish(` above cover theirs).
            ".page_unpublish(",
            ".pages(",
            // The desktop's page commands module, which a helper could
            // otherwise be called through.
            "relay_pages::",
        ] {
            if text.contains(needle) {
                return Some(needle);
            }
        }
        let mut rest = text;
        while let Some(at) = rest.find("pages::{") {
            let inner = &rest[at + "pages::{".len()..];
            let end = inner.find('}').unwrap_or(inner.len());
            if inner[..end].contains("outgoing") {
                return Some("pages::{outgoing}");
            }
            rest = inner;
        }
        None
    }

    assert_eq!(
        reaches_pages("use crate::relay::pages::{outgoing};"),
        Some("pages::{outgoing}")
    );
    assert_eq!(
        reaches_pages("use crate::relay::pages::{\n    PageRequest,\n    outgoing as o,\n};"),
        Some("pages::{outgoing}")
    );
    assert_eq!(
        reaches_pages("use crate::relay::mailbox::pages::{PageId};"),
        None
    );
    assert_eq!(
        reaches_pages(r#""page.drop" => relay_ui::control(&app)?.page_unpublish(&id).await,"#),
        Some(".page_unpublish(")
    );
    assert_eq!(
        reaches_pages(r#""page.list" => relay_ui::control(&app)?.pages().await,"#),
        Some(".pages(")
    );
    assert_eq!(
        reaches_pages(r#""page.list" => crate::commands::relay_pages::list(&app).await,"#),
        Some("relay_pages::")
    );
    // A helper in `main.rs` is caught; its registrations are not.
    let main_rs = "commands::relay_pages::relay_page_publish,\n\
                   fn pages(app: &AppHandle) { commands::relay_pages::list(app) }";
    assert_eq!(
        reaches_pages(&super::share_reach::without_registrations(main_rs)),
        Some("relay_pages::")
    );
    assert_eq!(
        reaches_pages(&super::share_reach::without_registrations(
            "commands::relay_pages::relay_page_publish,"
        )),
        None
    );

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let allowed = [
        "src/relay/pages/",
        "src/relay/tests/",
        "src/relay/control/pages.rs",
        "src-tauri/src/commands/relay_pages.rs",
        // Re-exports the page rows of its own `relay_pages` table module.
        "src/db/mod.rs",
        "src/db/relay_pages.rs",
    ];
    let mut scanned = 0;
    for top in [
        "src",
        "src-tauri/src",
        "src-server/src",
        "src-cli/src",
        "src-mobile/src",
    ] {
        let dir = root.join(top);
        assert!(dir.is_dir(), "{top} is missing");
        let mut found = Vec::new();
        files(&dir, &mut found);
        for path in found {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            scanned += 1;
            if allowed.iter().any(|a| rel.starts_with(a)) {
                continue;
            }
            let mut text = std::fs::read_to_string(&path).unwrap();
            // `main.rs` registers the page commands, and only that is allowed.
            if rel == "src-tauri/src/main.rs" {
                text = super::share_reach::without_registrations(&text);
            }
            if let Some(needle) = reaches_pages(&text) {
                panic!("{rel} references {needle}");
            }
        }
    }
    assert!(scanned > 100, "the source scan found too few files");
    for rel in ["src-tauri/src/ipc.rs", "src-tauri/src/remote_host.rs"] {
        let text = std::fs::read_to_string(root.join(rel)).unwrap();
        assert!(!text.contains("relay_page"), "{rel} has a relay_page arm");
    }
}
