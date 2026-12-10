//! Relay phase 3 pages end to end (#1283): a document version published
//! as a public page and as a private link through the real relay, read
//! back from its real content host, republished in place with the pasted
//! link, unpublished, and expired.
//!
//! Page ids, URLs and keys are secrets (D83), and this suite runs with
//! `--nocapture`: no assertion here formats one, so a failure prints only
//! fixed text.

use claudette::documents::store::DocumentStore;
use claudette::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};
use claudette::relay::http::{HttpBackend, HttpRequest, Method};
use claudette::relay::mailbox::{PageId, open_link, parse_private_link};
use claudette::relay::pages::outgoing::{self, PagesContext, PublishMode, RelayReadable};

use super::*;

/// `GET url`, no token: the status and body.
async fn get(url: &str) -> (u16, Vec<u8>) {
    let resp = ReqwestBackend::new()
        .unwrap()
        .send(HttpRequest {
            method: Method::Get,
            url: url.to_string(),
            bearer: None,
            body: None,
            binary: None,
            limits: Default::default(),
        })
        .await
        .expect("content host reachable");
    (resp.status, resp.body)
}

fn author() -> WriteOrigin {
    WriteOrigin {
        source: WriteSource::Cli,
        author: DocumentAuthor::default(),
    }
}

/// Poll until `url` answers `status`, bounded by [`WAIT`].
async fn wait_status(url: &str, status: u16, what: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        if get(url).await.0 == status {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn pages_publish_republish_unpublish_and_expire_against_the_real_relay() {
    let env = env();
    let content_url = std::env::var("RELAY_E2E_CONTENT_URL")
        .expect("RELAY_E2E_CONTENT_URL is not set: run this suite with `make relay-e2e`");
    let device = Device::new("pages-desk", &env.origin);
    let client = sign_in_root(&env, &device, "E2E Pages").await;
    // `RELAY_FEATURE_PAGES=false make relay-e2e`, or an older relay under
    // RELAY_DIR, has no pages: nothing to test then. With this checkout's
    // relay and pages on, the script sets RELAY_E2E_EXPECT_PAGES=1 and a
    // relay without pages is a failure, not a skip.
    let Some(config) = client.pages_config() else {
        assert!(
            std::env::var("RELAY_E2E_EXPECT_PAGES").as_deref() != Ok("1"),
            "RELAY_E2E_EXPECT_PAGES=1 but the relay does not offer pages"
        );
        eprintln!("pages are off at this relay: skipped");
        client.shutdown().await;
        return;
    };
    assert_eq!(config.content_origin.as_str(), content_url);

    let root = device.dir.path().join("documents");
    let ctx = PagesContext {
        db_path: &device.db_path(),
        documents_root: &root,
    };
    let doc = {
        let db = Database::open(&device.db_path()).unwrap();
        DocumentStore::new(&db, root.clone())
            .create(
                &NewDocument {
                    title: Some("E2E page".into()),
                    html: "<html><head><title>E2E</title></head><body><p>one</p></body></html>"
                        .into(),
                    ..Default::default()
                },
                &author(),
            )
            .unwrap()
            .document
            .id
    };
    let exported = |n: u32| {
        let db = Database::open(&device.db_path()).unwrap();
        DocumentStore::new(&db, root.clone())
            .export_html(&doc, Some(n))
            .unwrap()
            .html
            .into_bytes()
    };
    let new_version = |html: &str| {
        let db = Database::open(&device.db_path()).unwrap();
        let store = DocumentStore::new(&db, root.clone());
        let current = store.get(&doc).unwrap().current_version;
        store
            .replace(&doc, current, html, None, &author())
            .unwrap()
            .version
            .number
    };

    // A public page: the content host serves exactly the exported HTML.
    let t = Instant::now();
    let public = outgoing::publish(
        &client,
        &ctx,
        &doc,
        None,
        PublishMode::Public(RelayReadable::confirmed_by_user()),
        None,
    )
    .await
    .expect("public page published");
    let public_url = public.link.expose().to_string();
    assert!(
        public_url.starts_with(&format!("{content_url}/p/")),
        "a public page lives on the content host"
    );
    let (status, body) = get(&format!("{public_url}/doc")).await;
    assert!(status == 200, "the public page's HTML is served");
    assert!(body == exported(1), "the public page is the exported HTML");
    let (status, _) = get(&public_url).await;
    assert!(status == 200, "the publisher frame is served");
    println!(
        "[relay-e2e] public page published and served: {:?}",
        t.elapsed()
    );

    // A private link: the relay holds ciphertext the link's key opens.
    let private = outgoing::publish(&client, &ctx, &doc, None, PublishMode::PrivateLink, None)
        .await
        .expect("private link published");
    let link = private.link.expose().to_string();
    let (page_id, key) =
        parse_private_link(&config.content_origin, &link).expect("a well-formed private link");
    let blob = client.fetch_link_blob(&config, &page_id).await.unwrap();
    let opened = open_link(&key, &page_id, &blob).expect("the key opens the blob");
    assert!(
        opened.as_slice() == exported(1).as_slice(),
        "the link opens the HTML"
    );

    // Republished in place with the pasted link: same key, new version.
    let v2 = new_version("<html><head></head><body><p>two</p></body></html>");
    let republished = outgoing::republish(
        &client,
        &ctx,
        &private.page.id,
        None,
        Some(&link),
        None,
        None,
    )
    .await
    .expect("private link republished in place");
    assert!(republished.link.is_none() && republished.replaces.is_none());
    assert_eq!(republished.page.revision, 2);
    let blob = client.fetch_link_blob(&config, &page_id).await.unwrap();
    let opened = open_link(&key, &page_id, &blob).expect("the old key opens revision 2");
    assert!(
        opened.as_slice() == exported(v2).as_slice(),
        "revision 2 is version 2"
    );

    let listed = outgoing::list(&client, &ctx).await.unwrap();
    assert!(listed.available && listed.synced);
    assert_eq!(listed.pages.len(), 2);

    // Unpublish: both disappear from the content host at once.
    outgoing::unpublish(&client, &ctx, &public.page.id)
        .await
        .expect("public page unpublished");
    let (status, _) = get(&format!("{public_url}/doc")).await;
    assert!(status == 404, "an unpublished public page is gone");
    outgoing::unpublish(&client, &ctx, &private.page.id)
        .await
        .expect("private link unpublished");
    let blob_url = format!("{content_url}/l/{}/blob", page_id.to_b64());
    assert!(get(&blob_url).await.0 == 404, "an unpublished link is gone");
    let listed = outgoing::list(&client, &ctx).await.unwrap();
    assert!(listed.pages.is_empty());

    // Expiry: a link that lives two seconds is gone after them, and the
    // list forgets it.
    let short = outgoing::publish(&client, &ctx, &doc, None, PublishMode::PrivateLink, Some(2))
        .await
        .expect("short-lived link published");
    let (short_id, _) = parse_private_link(&config.content_origin, short.link.expose()).unwrap();
    let short_blob = format!("{content_url}/l/{}/blob", short_id.to_b64());
    assert!(
        get(&short_blob).await.0 == 200,
        "the link is live before its expiry"
    );
    wait_status(&short_blob, 404, "the link to expire").await;
    let listed = outgoing::list(&client, &ctx).await.unwrap();
    assert!(listed.pages.is_empty(), "an expired page is forgotten");

    // Unknown ids answer exactly like expired ones.
    let unknown = format!("{content_url}/l/{}/blob", PageId::generate().to_b64());
    assert!(get(&unknown).await.0 == 404);

    client.shutdown().await;
}
