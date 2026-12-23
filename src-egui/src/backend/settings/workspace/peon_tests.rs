//! The OpenPeon registry client against a local fake upstream.

use claudette::model::cesp::{InstalledPack, RegistryPack};

use super::peon;
use crate::backend::settings::fake_http::{self, serve};

fn pack(name: &str, lang: Option<&str>, r#ref: &str) -> RegistryPack {
    RegistryPack {
        name: name.into(),
        display_name: format!("{name} pack"),
        description: Some("Retro arcade bleeps".into()),
        language: lang.map(str::to_string),
        source_repo: "peonping/packs".into(),
        source_ref: r#ref.into(),
        source_path: format!("packs/{name}"),
        categories: vec!["task.complete".into()],
        sound_count: 3,
        total_size_bytes: 2048,
    }
}

#[tokio::test]
async fn registry_fetch_parses_the_index() {
    let srv = serve(vec![(
        "GET /registry/index.json",
        fake_http::json(
            200,
            r#"{"version":1,"packs":[{"name":"peon","display_name":"Peon","source_repo":"a/b","source_ref":"v1","source_path":"p"}]}"#,
        ),
    )])
    .await;
    let packs = peon::fetch_registry(&format!("{}/registry/index.json", srv.base))
        .await
        .unwrap();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].display_name, "Peon");
    assert_eq!(packs[0].sound_count, 0);
}

#[tokio::test]
async fn registry_errors_are_reported() {
    let srv = serve(vec![
        ("GET /bad", fake_http::json(200, "not json")),
        ("GET /down", fake_http::json(503, "{}")),
    ])
    .await;
    let e = peon::fetch_registry(&format!("{}/bad", srv.base))
        .await
        .unwrap_err();
    assert!(e.starts_with("Failed to parse registry"), "{e}");
    let e = peon::fetch_registry(&format!("{}/down", srv.base))
        .await
        .unwrap_err();
    assert!(e.contains("HTTP 503"), "{e}");
}

#[tokio::test]
async fn pack_download_returns_the_archive_bytes() {
    let srv = serve(vec![(
        "GET /peonping/packs/archive/v2.tar.gz",
        fake_http::Reply {
            status: 200,
            body: vec![0x1f, 0x8b, 1, 2, 3],
        },
    )])
    .await;
    let url = peon::pack_archive_url(&srv.base, "peonping/packs", "v2").unwrap();
    assert_eq!(
        peon::download(&url).await.unwrap(),
        vec![0x1f, 0x8b, 1, 2, 3]
    );
    let missing = peon::pack_archive_url(&srv.base, "peonping/packs", "nope").unwrap();
    assert!(
        peon::download(&missing)
            .await
            .unwrap_err()
            .contains("HTTP 404")
    );
}

#[test]
fn archive_and_page_urls_are_encoded() {
    assert_eq!(
        peon::pack_archive_url("https://github.com", "owner/repo", "v1.2").unwrap(),
        "https://github.com/owner/repo/archive/v1.2.tar.gz"
    );
    assert_eq!(
        peon::pack_archive_url("https://github.com", "o/r", "a b").unwrap(),
        "https://github.com/o/r/archive/a%20b.tar.gz"
    );
    assert_eq!(
        peon::pack_page_url("my pack"),
        "https://openpeon.com/packs/my%20pack"
    );
}

#[tokio::test]
async fn install_refuses_unsafe_pack_names_before_downloading() {
    let e = peon::install(pack("../escape", None, "v1"))
        .await
        .unwrap_err();
    assert!(!e.is_empty());
}

#[test]
fn update_badge_and_filters() {
    let p = pack("peon", Some("en"), "v2");
    let installed = InstalledPack {
        name: "peon".into(),
        display_name: "Peon".into(),
        version: "1".into(),
        categories: vec![],
        sound_count: 1,
        installed_ref: Some("v1".into()),
        update_available: false,
    };
    assert!(peon::has_update(Some(&installed), &p));
    assert!(!peon::has_update(None, &p));
    let mut same = installed.clone();
    same.installed_ref = Some("v2".into());
    assert!(!peon::has_update(Some(&same), &p));

    let all = vec![
        pack("peon", Some("en"), "v1"),
        pack("orc", Some("ja"), "v1"),
    ];
    assert_eq!(peon::filter(&all, "", "all").len(), 2);
    assert_eq!(peon::filter(&all, "", "ja")[0].name, "orc");
    assert_eq!(peon::filter(&all, "ORC", "all").len(), 1);
    assert_eq!(peon::filter(&all, "arcade", "all").len(), 2);
    assert_eq!(peon::filter(&all, "task.complete", "en").len(), 1);
    assert!(peon::filter(&all, "zzz", "all").is_empty());
    assert_eq!(peon::format_bytes(512), "512 B");
    assert_eq!(peon::format_bytes(2048), "2 KB");
    assert_eq!(peon::format_bytes(3 * 1024 * 1024 / 2), "1.5 MB");
}
