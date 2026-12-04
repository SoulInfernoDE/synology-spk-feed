//! Runs spkfeed against a stand-in Forgejo package registry and checks the
//! whole path Package Center takes: feed, download, icon, access control.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use md5::{Digest as _, Md5};
use serde_json::{Value, json};

const TOKEN: &str = "test-token";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nicon";

fn spk(package: &str, version: &str, arch: &str, extra: &str) -> Vec<u8> {
    let info = format!(
        "package=\"{package}\"\nversion=\"{version}\"\narch=\"{arch}\"\nos_min_ver=\"7.0-40000\"\ndisplayname=\"{package} display\"\ndescription=\"English\"\ndescription_ger=\"Deutsch\"\nmaintainer=\"Someone\"\n{extra}"
    );
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in [
        ("INFO", info.as_bytes()),
        ("package.tgz", b"payload".as_slice()),
        ("PACKAGE_ICON.PNG", PNG),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, data).unwrap();
    }
    builder.into_inner().unwrap()
}

fn files() -> Vec<(&'static str, &'static str, &'static str, Vec<u8>)> {
    vec![
        (
            "demo",
            "1.0-1",
            "demo-1.0-1-noarch.spk",
            spk("demo", "1.0-1", "noarch", ""),
        ),
        (
            "demo",
            "1.1-1",
            "demo-1.1-1-noarch.spk",
            spk("demo", "1.1-1", "noarch", "beta=\"yes\"\n"),
        ),
        (
            "tool",
            "2.0-1",
            "tool-2.0-1-aarch64.spk",
            spk("tool", "2.0-1", "aarch64", ""),
        ),
        (
            "tool",
            "2.0-1",
            "tool-2.0-1-x86_64.spk",
            spk("tool", "2.0-1", "x86_64", ""),
        ),
    ]
}

async fn fake_forgejo() -> SocketAddr {
    async fn packages() -> impl IntoResponse {
        axum::Json(json!([
            {"name": "demo", "version": "1.0-1"},
            {"name": "demo", "version": "1.1-1"},
            {"name": "tool", "version": "2.0-1"},
        ]))
    }
    async fn package_files(
        headers: HeaderMap,
        Path((name, version)): Path<(String, String)>,
    ) -> impl IntoResponse {
        if headers.get("authorization").and_then(|v| v.to_str().ok())
            != Some(&format!("token {TOKEN}"))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let list: Vec<Value> = files()
            .into_iter()
            .filter(|(n, v, _, _)| *n == name && *v == version)
            .map(|(_, _, file, data)| json!({"id": 1, "Size": data.len(), "name": file, "sha256": hex::encode(sha2::Sha256::digest(&data))}))
            .collect();
        axum::Json(list).into_response()
    }
    async fn download(
        headers: HeaderMap,
        Path((name, version, file)): Path<(String, String, String)>,
    ) -> impl IntoResponse {
        if headers.get("authorization").and_then(|v| v.to_str().ok())
            != Some(&format!("token {TOKEN}"))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        match files()
            .into_iter()
            .find(|(n, v, f, _)| *n == name && *v == version && *f == file)
        {
            Some((_, _, _, data)) => data.into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }
    let app = Router::new()
        .route("/api/v1/packages/example-org", get(packages))
        .route(
            "/api/v1/packages/example-org/generic/{name}/{version}/files",
            get(package_files),
        )
        .route(
            "/api/packages/example-org/generic/{name}/{version}/{file}",
            get(download),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

fn md5_of(data: &[u8]) -> String {
    hex::encode(Md5::digest(data))
}

const HOOK_SECRET: &str = "hook-secret-value-long-enough";
const FEED_SECRET: &str = "Zm9vYmFyYmF6cXV4c2VjcmV0dmFsdWUxMjM0NTY3";

async fn start_spkfeed(forgejo: SocketAddr, dir: &std::path::Path) -> SocketAddr {
    spkfeed::config::set_secret_dirs(vec![std::env::temp_dir()]);
    std::fs::write(dir.join("token"), TOKEN).unwrap();
    std::fs::write(dir.join("feed-secret"), FEED_SECRET).unwrap();
    std::fs::write(dir.join("hook-secret"), HOOK_SECRET).unwrap();
    let text = format!(
        r#"
        [cache]
        dir = "{cache}"
        refresh_interval = "1h"
        [limits]
        requests_per_minute = 1000
        downloads_per_minute = 1000
        [webhook]
        secret_file = "{hook}"
        [[source]]
        id = "forgejo"
        kind = "forgejo-packages"
        base_url = "http://{forgejo}"
        owner = "example-org"
        token_file = "{token}"
        [[feed]]
        id = "public"
        path = "/"
        [[feed]]
        id = "private"
        path = "/private"
        secret_file = "{secret}"
        allow_from = ["2001:db8:1::/48"]
        "#,
        cache = dir.join("cache").display(),
        token = dir.join("token").display(),
        secret = dir.join("feed-secret").display(),
        hook = dir.join("hook-secret").display(),
    );
    let config = spkfeed::config::Config::parse(&text).unwrap();
    let app = spkfeed::start(&config).unwrap();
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

async fn wait_ready(client: &reqwest::Client, base: &str) {
    for _ in 0..100 {
        if let Ok(r) = client.get(format!("{base}/healthz")).send().await
            && r.status().is_success()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("spkfeed did not become ready");
}

const DSM_QUERY: &str = "package_update_channel=beta&unique=synology_geminilake_920%2B&build=90080&language=ger&major=7&micro=1&arch=geminilake&minor=4&timezone=UTC&nano=0";

#[tokio::test]
async fn serves_feed_downloads_and_icons() {
    let dir = tempfile::tempdir().unwrap();
    let forgejo = fake_forgejo().await;
    let addr = start_spkfeed(forgejo, dir.path()).await;
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();
    wait_ready(&client, &base).await;

    // Beta channel device on x86_64: newest demo (beta) and the x86_64 tool build.
    let feed: Value = client
        .get(format!("{base}/?{DSM_QUERY}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let packages = feed["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 2, "{feed}");
    let demo = packages.iter().find(|p| p["package"] == "demo").unwrap();
    assert_eq!(demo["version"], "1.1-1");
    assert_eq!(demo["desc"], "Deutsch");
    assert_eq!(
        demo["version"], "1.1-1",
        "the beta version reaches a beta device"
    );
    assert!(
        demo.get("beta").is_none(),
        "but DSM is not told, see docs/protocol.md"
    );
    let tool = packages.iter().find(|p| p["package"] == "tool").unwrap();
    assert!(
        tool["link"].as_str().unwrap().ends_with("")
            && tool["link"]
                .as_str()
                .unwrap()
                .contains("tool-2.0-1-x86_64.spk")
    );

    // The same list if the device does not encode the "+" of its model, by GET and POST.
    let plain = DSM_QUERY.replace("%2B", "+");
    assert!(plain.contains("920+&"));
    let names = |feed: &Value| -> Vec<(String, String)> {
        let text = |p: &Value, key: &str| p[key].as_str().unwrap().to_owned();
        feed["packages"]
            .as_array()
            .unwrap_or_else(|| panic!("{feed}"))
            .iter()
            .map(|p| (text(p, "package"), text(p, "version")))
            .collect()
    };
    let by_get: Value = client
        .get(format!("{base}/?{plain}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(names(&by_get), names(&feed));
    let by_post: Value = client
        .post(format!("{base}/"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(plain)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(names(&by_post), names(&feed));

    // Stable channel device gets the stable demo.
    let stable_query = DSM_QUERY.replace("package_update_channel=beta&", "");
    let stable: Value = client
        .get(format!("{base}/?{stable_query}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let demo_stable = stable["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["package"] == "demo")
        .unwrap();
    assert_eq!(demo_stable["version"], "1.0-1");

    // The download link works and matches size and md5.
    let link = tool["link"].as_str().unwrap();
    let bytes = client
        .get(link)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(bytes.len() as u64, tool["size"].as_u64().unwrap());
    assert_eq!(md5_of(&bytes), tool["md5"].as_str().unwrap());

    // The icon link works.
    let icon = tool["thumbnail"][0].as_str().unwrap();
    let icon_response = client.get(icon).send().await.unwrap();
    assert_eq!(icon_response.status(), 200);
    assert_eq!(icon_response.bytes().await.unwrap().as_ref(), PNG);

    // A tampered signature is refused.
    let tampered = link.replace("&s=", "&s=x");
    assert_eq!(client.get(&tampered).send().await.unwrap().status(), 403);
    let unsigned = link.split('?').next().unwrap();
    assert_eq!(client.get(unsigned).send().await.unwrap().status(), 404);

    // Private feed: wrong secret and a client outside allow_from both see 404.
    assert_eq!(
        client
            .get(format!("{base}/private/wrong?{DSM_QUERY}"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        client
            .get(format!("{base}/private/{FEED_SECRET}?{DSM_QUERY}"))
            .send()
            .await
            .unwrap()
            .status(),
        404,
        "127.0.0.1 is not in allow_from"
    );

    // Missing parameters: JSON error for clients, info page for browsers.
    assert_eq!(
        client
            .get(format!("{base}/"))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let page = client
        .get(format!("{base}/"))
        .header("accept", "text/html")
        .header("accept-language", "de-DE")
        .send()
        .await
        .unwrap();
    let csp = page.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(csp.contains("default-src 'none'"));
    let html = page.text().await.unwrap();
    assert!(html.contains("Synology-Paketquelle"), "{html}");
    assert!(html.contains("demo display"));

    // Webhooks need a valid HMAC signature.
    use hmac::{KeyInit, Mac};
    let body = br#"{"action":"published"}"#;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(HOOK_SECRET.as_bytes()).unwrap();
    mac.update(body);
    let good = hex::encode(mac.finalize().into_bytes());
    let hook = format!("{base}/hooks/refresh");
    let response = client
        .post(&hook)
        .header("x-forgejo-signature", &good)
        .body(body.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    let response = client
        .post(&hook)
        .header("x-forgejo-signature", "00")
        .body(body.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    let response = client.post(&hook).body(body.to_vec()).send().await.unwrap();
    assert_eq!(response.status(), 401);

    // Unsupported methods and unknown paths.
    assert_eq!(
        client
            .delete(format!("{base}/"))
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    assert_eq!(
        client
            .get(format!("{base}/nothing"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}
