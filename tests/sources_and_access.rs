//! Forgejo release attachments, and a private feed from the allowed and from
//! other networks.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::{Value, json};

fn spk() -> Vec<u8> {
    let info = "package=\"demo\"\nversion=\"1.0-1\"\narch=\"noarch\"\nos_min_ver=\"7.0-40000\"\n";
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(info.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "INFO", info.as_bytes())
        .unwrap();
    builder.into_inner().unwrap()
}

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some("token t0k")
}

async fn listen(app: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    addr
}

#[tokio::test]
async fn release_source_behind_a_private_feed() {
    let releases = get(|headers: HeaderMap| async move {
        if !authorized(&headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let asset = |uuid: &str, name: &str| json!({"id": 1, "name": name, "size": spk().len(), "uuid": uuid});
        axum::Json(json!([
            {"tag_name": "v1", "assets": [asset("good", "demo.spk"), asset("x", "notes.txt")]},
            {"tag_name": "draft", "draft": true, "assets": [asset("x", "draft.spk")]},
            {"tag_name": "pre", "prerelease": true, "assets": [asset("x", "pre.spk")]},
        ]))
        .into_response()
    });
    let attachment = get(|headers: HeaderMap| async move {
        if authorized(&headers) {
            spk().into_response()
        } else {
            StatusCode::UNAUTHORIZED.into_response()
        }
    });
    let forgejo = listen(
        Router::new()
            .route("/api/v1/repos/o/r/releases", releases)
            .route("/attachments/good", attachment),
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    spkfeed::config::set_secret_dirs(vec![std::env::temp_dir()]);
    std::fs::write(dir.path().join("token"), "t0k").unwrap();
    std::fs::write(dir.path().join("secret"), "s3cret-path-long-enough-0").unwrap();
    let d = dir.path().display();
    let config = spkfeed::config::Config::parse(&format!(
        r#"
        [server]
        trusted_proxies = ["127.0.0.1/32"]
        [cache]
        dir = "{d}/cache"
        [[source]]
        id = "rel"
        kind = "forgejo-releases"
        base_url = "http://{forgejo}"
        repos = ["o/r"]
        token_file = "{d}/token"
        [[feed]]
        id = "private"
        path = "/private"
        secret_file = "{d}/secret"
        allow_from = ["2001:db8:1::/48"]
        "#
    ))
    .unwrap();
    let base = format!("http://{}", listen(spkfeed::start(&config).unwrap()).await);
    let client = reqwest::Client::new();
    for _ in 0..100 {
        let response = client.get(format!("{base}/healthz")).send().await;
        if response.is_ok_and(|r| r.status().is_success()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let from = |url: String, ip: &'static str| client.get(url).header("x-forwarded-for", ip).send();
    let feed = |path: &str| format!("{base}{path}?arch=geminilake&build=90080");
    let inside = "2001:db8:1::5";
    let outside = "2001:db8:2::9";

    let response = from(feed("/private/s3cret-path-long-enough-0"), inside)
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    let packages = body["packages"].as_array().unwrap();
    assert_eq!(
        packages.len(),
        1,
        "drafts, pre-releases and other files stay out"
    );
    let link = packages[0]["link"].as_str().unwrap().to_owned();

    for (path, ip) in [
        ("/private/s3cret-path-long-enough-0", outside),
        ("/private/wrong", inside),
        ("/private", inside),
    ] {
        assert_eq!(
            from(feed(path), ip).await.unwrap().status(),
            404,
            "{path} {ip}"
        );
    }

    let download = from(link.clone(), inside).await.unwrap();
    assert_eq!(download.status(), 200);
    assert_eq!(download.bytes().await.unwrap().as_ref(), spk());
    assert_eq!(from(link, outside).await.unwrap().status(), 404);
}

#[tokio::test]
async fn prereleases_left_out_are_named() {
    let releases = get(|| async {
        let asset = |name: &str| json!({"id": 1, "name": name, "size": 10, "uuid": "u"});
        axum::Json(json!([
            {"tag_name": "v2-beta", "prerelease": true, "assets": [asset("demo-2.spk")]},
            {"tag_name": "v1", "assets": [asset("demo-1.spk")]},
            {"tag_name": "notes", "prerelease": true, "assets": [asset("notes.txt")]},
        ]))
    });
    let forgejo = listen(Router::new().route("/api/v1/repos/o/r/releases", releases)).await;
    let config = |prereleases: bool| {
        spkfeed::config::Config::parse(&format!(
            r#"
            [[source]]
            id = "rel"
            kind = "forgejo-releases"
            base_url = "http://{forgejo}"
            repos = ["o/r"]
            prereleases = {prereleases}
            [[feed]]
            id = "f"
            "#
        ))
        .unwrap()
    };
    let source = spkfeed::source::Source::new(&config(false).sources[0]).unwrap();
    let listed = source.list().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(source.skipped_prereleases(), vec!["o/r v2-beta".to_owned()]);

    let source = spkfeed::source::Source::new(&config(true).sources[0]).unwrap();
    assert_eq!(source.list().await.unwrap().len(), 2);
    assert!(source.skipped_prereleases().is_empty());
}
