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
            .export_html_without_resources(&doc, Some(n))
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

// ---- Phase 3 end to end on a local relay (#1285) ----

use phase3::{offered, page_secret};

/// A response from the content host: status, headers and body.
struct Got {
    status: u16,
    headers: reqwest::header::HeaderMap,
    body: Vec<u8>,
}

impl Got {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map(|v| v.to_str().expect("an ASCII header"))
            .unwrap_or_else(|| panic!("no {name} header"))
    }
}

/// `GET url` without following redirects; `dest` is sent as
/// `Sec-Fetch-Dest`, as a browser would.
async fn fetch(url: &str, dest: Option<&str>) -> Got {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut req = client.get(url);
    if let Some(dest) = dest {
        req = req.header("sec-fetch-dest", dest);
    }
    let resp = req.send().await.expect("content host reachable");
    Got {
        status: resp.status().as_u16(),
        headers: resp.headers().clone(),
        body: resp.bytes().await.unwrap().to_vec(),
    }
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// The headers every content-host response carries (§22.2).
fn assert_content_headers(got: &Got, what: &str) {
    for (name, value) in [
        ("x-robots-tag", "noindex, nofollow, noarchive"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "private, no-store"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=()",
        ),
    ] {
        assert_eq!(got.header(name), value, "{what}: {name}");
    }
    assert!(got.headers.get("set-cookie").is_none(), "{what}: a cookie");
}

/// A signed-in desktop on a relay with pages, or `None` (skipped).
async fn pages_device(
    env: &Env,
    name: &'static str,
) -> Option<(
    Device,
    RelayClient,
    claudette::relay::pages::PagesConfig,
    String,
)> {
    let content_url = std::env::var("RELAY_E2E_CONTENT_URL")
        .expect("RELAY_E2E_CONTENT_URL is not set: run this suite with `make relay-e2e`");
    let device = Device::new(name, &env.origin);
    let client = sign_in_root(env, &device, &format!("E2E {name}")).await;
    let config = client.pages_config();
    if !offered(config.is_some(), "RELAY_E2E_EXPECT_PAGES", "pages") {
        client.shutdown().await;
        return None;
    }
    let config = config.unwrap();
    assert_eq!(config.content_origin.as_str(), content_url);
    Some((device, client, config, content_url))
}

fn new_document(device: &Device, html: &str) -> String {
    let root = device.dir.path().join("documents");
    let db = Database::open(&device.db_path()).unwrap();
    DocumentStore::new(&db, root)
        .create(
            &NewDocument {
                title: Some("E2E page".into()),
                html: html.into(),
                ..Default::default()
            },
            &author(),
        )
        .unwrap()
        .document
        .id
}

/// A unique marker for a page's plaintext, recorded as a page secret.
fn marker() -> String {
    let m = format!("e2e-marker-{}", Uuid::new_v4().simple());
    page_secret(&m);
    m
}

/// A page id from its URL (`.../p/<id>` or `.../l/<id>#...`), recorded.
fn page_id_of(url: &str) -> String {
    let path = url.split('#').next().unwrap();
    let id = path.rsplit('/').next().unwrap().to_string();
    assert_eq!(id.len(), 22, "a page id is 22 characters");
    page_secret(&id);
    page_secret(url);
    if let Some((_, fragment)) = url.split_once('#') {
        page_secret(fragment);
        for pair in fragment.split('&') {
            if let Some(key) = pair.strip_prefix("k=") {
                page_secret(key);
            }
        }
    }
    id
}

/// Case 9: a public page is served from the content host, a second
/// origin, inside the relay's publisher frame and with its headers: the
/// frame's fixed policy, the document sandbox policy on the HTML, noindex
/// and no referrer. Opened directly in a browser, the HTML redirects to
/// the frame. The relay origin serves no page.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_public_page_is_served_with_its_headers_and_publisher_frame() {
    let env = env();
    let Some((device, client, _config, content_url)) = pages_device(&env, "pages-public").await
    else {
        return;
    };
    let mark = marker();
    let doc = new_document(&device, &format!("<p>{mark}</p>"));
    let root = device.dir.path().join("documents");
    let ctx = PagesContext {
        db_path: &device.db_path(),
        documents_root: &root,
    };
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
    let url = public.link.expose().to_string();
    let id = page_id_of(&url);
    assert!(
        url == format!("{content_url}/p/{id}"),
        "a public page lives on the content host"
    );

    // The publisher frame: its own fixed policy, the bar, the sandboxed
    // document frame.
    let frame = fetch(&url, Some("document")).await;
    assert_eq!(frame.status, 200, "the publisher frame");
    assert_content_headers(&frame, "frame");
    assert_eq!(
        frame.header("content-security-policy"),
        "default-src 'none'; style-src 'self'; img-src 'self'; frame-src 'self'; \
         form-action 'self'; base-uri 'none'; frame-ancestors 'none'"
    );
    let iframe = format!(
        "<iframe class=\"doc\" title=\"Published page\" sandbox=\"allow-scripts allow-popups\" \
         referrerpolicy=\"no-referrer\" src=\"/p/{id}/doc\">"
    );
    assert!(
        contains(&frame.body, &iframe),
        "the sandboxed document frame"
    );
    assert!(
        contains(&frame.body, "E2E pages-public"),
        "the publisher's name"
    );
    assert!(
        contains(&frame.body, "not verified"),
        "the name is labelled unverified"
    );
    assert!(
        contains(
            &frame.body,
            &client
                .own_pin()
                .unwrap()
                .unwrap()
                .log()
                .account_fingerprint()
        ),
        "the publisher's account fingerprint"
    );
    assert!(
        contains(&frame.body, &format!("/p/{id}/report")),
        "the Report link"
    );
    assert!(
        !contains(&frame.body, &mark),
        "the frame never inlines the page"
    );

    // The HTML, as the frame loads it: byte for byte, under the document
    // sandbox policy that only the content host may frame.
    let html = fetch(&format!("{url}/doc"), Some("iframe")).await;
    assert_eq!(html.status, 200, "the page's HTML");
    assert_content_headers(&html, "doc");
    assert_eq!(html.header("content-type"), "text/html; charset=utf-8");
    let defaults = claudette::documents::settings::DEFAULT_CDN_ALLOWLIST;
    assert_eq!(
        html.header("content-security-policy"),
        format!(
            "{}; frame-ancestors {content_url}; sandbox allow-scripts allow-popups",
            claudette::documents::csp::meta_policy(defaults)
        )
    );
    let exported = {
        let db = Database::open(&device.db_path()).unwrap();
        DocumentStore::new(&db, root.clone())
            .export_html_without_resources(&doc, Some(1))
            .unwrap()
            .html
            .into_bytes()
    };
    assert!(html.body == exported, "the stored HTML, unchanged");
    assert!(contains(&html.body, &mark));

    // Opened directly: sent to the frame, so the publisher bar shows.
    let direct = fetch(&format!("{url}/doc"), Some("document")).await;
    assert_eq!(direct.status, 303, "a direct open is redirected");
    assert!(
        direct.header("location") == format!("/p/{id}"),
        "to the publisher frame"
    );
    assert_content_headers(&direct, "redirect");
    assert!(!contains(&direct.body, &mark));

    // The relay origin serves no page (§22.2).
    let on_relay = fetch(&format!("{}/p/{id}", env.origin.as_str()), None).await;
    assert_eq!(on_relay.status, 404, "the relay origin serves no page");
    println!("[relay-e2e] public page served with its frame and headers");

    client.shutdown().await;
}

/// Case 10: a private link leaves only ciphertext on the relay. The
/// relay's stored content for the link, and the blob the content host
/// serves, do not contain the page's text; the link's key opens it. The
/// same query finds a public page's text, so the check can fail. The
/// reader page is the same bytes for every link.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_private_link_leaves_only_ciphertext_on_the_relay() {
    let env = env();
    let Some((device, client, config, content_url)) = pages_device(&env, "pages-private").await
    else {
        return;
    };
    let account = client.own_account().unwrap();
    let mark = marker();
    let doc = new_document(&device, &format!("<p>{mark}</p>"));
    let root = device.dir.path().join("documents");
    let ctx = PagesContext {
        db_path: &device.db_path(),
        documents_root: &root,
    };
    let private = outgoing::publish(&client, &ctx, &doc, None, PublishMode::PrivateLink, None)
        .await
        .expect("private link published");
    let link = private.link.expose().to_string();
    page_id_of(&link);
    let (page_id, key) = parse_private_link(&config.content_origin, &link).expect("a private link");

    // What the relay stores, read from its database: one private link,
    // without the marker. The public page below is the control.
    let with_marker = |mode: u8| {
        format!(
            "SELECT count(*) FROM pages WHERE account_id = '{account}' AND mode = {mode} \
             AND content IS NOT NULL AND position('\\x{}'::bytea in content) > 0",
            hex::encode(&mark)
        )
    };
    let stored = format!(
        "SELECT count(*) FROM pages WHERE account_id = '{account}' AND mode = 2 \
         AND content IS NOT NULL"
    );
    assert_eq!(psql(&env, &stored).await, "1", "the relay stores the link");
    assert_eq!(
        psql(&env, &with_marker(2)).await,
        "0",
        "the relay's copy of the link holds no plaintext"
    );

    // What the content host serves.
    let blob_url = format!("{content_url}/l/{}/blob", page_id.to_b64());
    let blob = fetch(&blob_url, None).await;
    assert_eq!(blob.status, 200, "the link's blob");
    assert_content_headers(&blob, "blob");
    assert_eq!(blob.header("content-type"), "application/octet-stream");
    assert!(!contains(&blob.body, &mark), "the blob holds no plaintext");
    let opened = open_link(&key, &page_id, &blob.body).expect("the key opens the blob");
    assert!(contains(&opened, &mark), "the key opens the page");

    // The reader page is fixed: the same bytes for another link, and no
    // page content.
    let reader = fetch(&link, Some("document")).await;
    assert_eq!(reader.status, 200, "the reader page");
    assert_content_headers(&reader, "reader");
    assert!(!contains(&reader.body, &mark));
    let other = outgoing::publish(&client, &ctx, &doc, None, PublishMode::PrivateLink, None)
        .await
        .expect("another private link");
    page_id_of(other.link.expose());
    let other_reader = fetch(other.link.expose(), Some("document")).await;
    assert!(
        reader.body == other_reader.body,
        "one reader page for every link"
    );

    // Control: a public page's text is visible to the same query.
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
    page_id_of(public.link.expose());
    assert_eq!(
        psql(&env, &with_marker(1)).await,
        "1",
        "the query finds a public page's text"
    );
    assert_eq!(psql(&env, &with_marker(2)).await, "0");
    println!("[relay-e2e] private link: the relay holds only ciphertext");

    client.shutdown().await;
}

/// Run the operator's takedown (`mix relay.pages.takedown`, PROTOCOL.md
/// §22.6) on this run's relay database, through the script's wrapper.
async fn takedown(page_id: &str) {
    let wrapper = std::env::var("RELAY_E2E_TAKEDOWN")
        .expect("RELAY_E2E_TAKEDOWN is not set: run this suite with `make relay-e2e`");
    let out = claudette::process::command(&wrapper)
        .arg(page_id)
        .output()
        .await
        .expect("the takedown task runs");
    // Its output is the operator's: shown on failure, without the id.
    assert!(
        out.status.success(),
        "takedown failed: {}{}",
        String::from_utf8_lossy(&out.stdout).replace(page_id, "<page id>"),
        String::from_utf8_lossy(&out.stderr).replace(page_id, "<page id>")
    );
}

/// Case 11: an unpublished page answers 404, like an unknown one (§22.5).
/// An operator takedown answers 410 on every path of the page (§22.6); the
/// page cannot be republished, is listed as taken down, and an unpublish
/// leaves it at 410.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn unpublish_answers_404_and_an_operator_takedown_410() {
    let env = env();
    let Some((device, client, _config, content_url)) = pages_device(&env, "pages-gone").await
    else {
        return;
    };
    let doc = new_document(&device, "<p>gone</p>");
    let root = device.dir.path().join("documents");
    let ctx = PagesContext {
        db_path: &device.db_path(),
        documents_root: &root,
    };
    let public = || {
        outgoing::publish(
            &client,
            &ctx,
            &doc,
            None,
            PublishMode::Public(RelayReadable::confirmed_by_user()),
            None,
        )
    };

    // Unpublished: 404, as an unknown page.
    let unpublished = public().await.expect("published");
    let id = page_id_of(unpublished.link.expose());
    outgoing::unpublish(&client, &ctx, &unpublished.page.id)
        .await
        .expect("unpublished");
    for path in [format!("/p/{id}"), format!("/p/{id}/doc")] {
        let got = fetch(&format!("{content_url}{path}"), Some("iframe")).await;
        assert_eq!(got.status, 404, "an unpublished page");
        assert_content_headers(&got, "unpublished");
    }

    // Taken down by the operator: 410 everywhere, for both modes.
    let taken = public().await.expect("published");
    let public_id = page_id_of(taken.link.expose());
    let private = outgoing::publish(&client, &ctx, &doc, None, PublishMode::PrivateLink, None)
        .await
        .expect("private link published");
    let private_id = page_id_of(private.link.expose());
    takedown(&public_id).await;
    takedown(&private_id).await;
    let gone_paths = [
        format!("/p/{public_id}"),
        format!("/p/{public_id}/doc"),
        format!("/p/{public_id}/report"),
        format!("/l/{private_id}"),
        format!("/l/{private_id}/blob"),
        format!("/l/{private_id}/frame"),
        format!("/l/{private_id}/report"),
    ];
    for path in &gone_paths {
        let got = fetch(&format!("{content_url}{path}"), Some("iframe")).await;
        assert_eq!(got.status, 410, "a taken-down page");
        assert_content_headers(&got, "taken down");
        assert!(!contains(&got.body, "gone</p>"), "none of the content");
    }

    // The publisher cannot put it back, and sees it taken down. The local
    // row still says live, so the relay answers the republish itself.
    {
        let db = Database::open(&device.db_path()).unwrap();
        let store = DocumentStore::new(&db, root.clone());
        let current = store.get(&doc).unwrap().current_version;
        store
            .replace(&doc, current, "<p>back</p>", None, &author())
            .unwrap();
    }
    let err = outgoing::republish(
        &client,
        &ctx,
        &taken.page.id,
        None,
        None,
        Some(RelayReadable::confirmed_by_user()),
        None,
    )
    .await
    .expect_err("a taken-down page cannot be republished");
    assert_eq!(err.code(), "page_taken_down");
    let listed = outgoing::list(&client, &ctx).await.unwrap();
    assert!(listed.synced);
    let states: Vec<&str> = listed.pages.iter().map(|p| p.state).collect();
    assert_eq!(states, ["taken_down", "taken_down"]);

    // Unpublishing a taken-down page changes nothing (§22.5).
    outgoing::unpublish(&client, &ctx, &taken.page.id)
        .await
        .expect("unpublish of a taken-down page");
    let got = fetch(&format!("{content_url}/p/{public_id}"), Some("document")).await;
    assert_eq!(got.status, 410, "still taken down");
    println!("[relay-e2e] unpublish answered 404, takedown 410 on every path");

    client.shutdown().await;
}
