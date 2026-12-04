//! Attacks. Every test stands for a row of `docs/fmea.toml`.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use serde_json::{Value, json};
use sha2::Digest as _;
use spkfeed::App;
use spkfeed::config::{self, Config};

fn spk(extra: &str, payload: u8) -> Vec<u8> {
    let info = format!(
        "package=\"demo\"\nversion=\"1-1\"\narch=\"noarch\"\nos_min_ver=\"7.0-40000\"\n{extra}"
    );
    let data = vec![payload; 400_000];
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in [("INFO", info.as_bytes()), ("package.tgz", &data)] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, data).unwrap();
    }
    builder.into_inner().unwrap()
}

#[derive(Default)]
struct Backend {
    file: Mutex<Vec<u8>>,
    stated: Mutex<Option<String>>,
    redirect_files: Mutex<Option<String>>,
    redirect_api: Mutex<Option<String>>,
    stall: AtomicBool,
    asked: Mutex<Vec<String>>,
}

async fn files(State(b): State<Arc<Backend>>) -> Response {
    if let Some(to) = b.redirect_api.lock().unwrap().clone() {
        return Redirect::temporary(&to).into_response();
    }
    let file = b.file.lock().unwrap();
    let hash = b
        .stated
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| hex::encode(sha2::Sha256::digest(&*file)));
    axum::Json(json!([{"name": "demo.spk", "size": file.len(), "sha256": hash}])).into_response()
}

async fn download(State(b): State<Arc<Backend>>) -> Response {
    if let Some(to) = b.redirect_files.lock().unwrap().clone() {
        return Redirect::temporary(&to).into_response();
    }
    let data = b.file.lock().unwrap().clone();
    if b.stall.load(Ordering::SeqCst) {
        let start =
            futures_util::stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from(data))]);
        return Body::from_stream(futures_util::StreamExt::chain(
            start,
            futures_util::stream::pending(),
        ))
        .into_response();
    }
    data.into_response()
}

async fn listen(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    format!("http://{addr}")
}

struct Setup {
    _dir: tempfile::TempDir,
    backend: Arc<Backend>,
    base: String,
}

const FEED: &str = "[[feed]]\nid = \"f\"\n";

async fn setup(backend: Backend, server: &str, rest: &str) -> Setup {
    config::set_secret_dirs(vec![std::env::temp_dir()]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), "t0k").unwrap();
    std::fs::write(dir.path().join("long"), "0123456789abcdef01234567").unwrap();
    let backend = Arc::new(backend);
    let url = listen(
        Router::new()
            .route("/api/v1/packages/o", get(|| async { axum::Json(json!([{"name": "demo", "version": "1"}])) }))
            .route("/api/v1/packages/o/generic/demo/1/files", get(files))
            .route("/api/packages/o/generic/demo/1/demo.spk", get(download))
            .route("/api/v1/users/w/repos", get(|| async {
                axum::Json(json!([{"full_name": "w/empty", "release_counter": 0}, {"full_name": "w/full", "release_counter": 2}, {"full_name": "w/old", "archived": true}]))
            }))
            .route("/api/v1/repos/w/{repo}/releases", get(|State(b): State<Arc<Backend>>, Path(repo): Path<String>| async move {
                b.asked.lock().unwrap().push(repo);
                axum::Json(json!([]))
            }))
            .with_state(Arc::clone(&backend)),
    )
    .await;
    let d = dir.path().display();
    let text = format!("[server]\n{server}\n[limits]\nrequests_per_minute = 100000\ndownloads_per_minute = 100000\n[cache]\npersist = false\nmax_age = \"off\"\n[[source]]\nid = \"s\"\nkind = \"forgejo-packages\"\nbase_url = \"{url}\"\nowner = \"o\"\ntoken_file = \"{d}/token\"\n{rest}")
        .replace("{url}", &url)
        .replace("{dir}", &d.to_string());
    let app = App::new(Config::parse(&text).unwrap()).unwrap();
    let base = listen(app.router()).await;
    for _ in 0..200 {
        if reqwest::get(format!("{base}/healthz"))
            .await
            .unwrap()
            .status()
            == 200
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Setup {
        _dir: dir,
        backend,
        base,
    }
}

fn with_file(file: Vec<u8>) -> Backend {
    Backend {
        file: Mutex::new(file),
        ..Backend::default()
    }
}

impl Setup {
    async fn get(&self, path: &str, forwarded: &str) -> reqwest::Response {
        let url = format!("{}{path}?arch=geminilake&build=90080", self.base);
        reqwest::Client::new()
            .get(url)
            .header("x-forwarded-for", forwarded)
            .send()
            .await
            .unwrap()
    }

    async fn packages(&self) -> Vec<Value> {
        let body: Value = self.get("/", "").await.json().await.unwrap();
        body["packages"].as_array().unwrap().clone()
    }

    async fn link(&self) -> String {
        self.packages().await[0]["link"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

#[tokio::test]
async fn forged_addresses_do_not_open_a_feed() {
    let feed = "[[feed]]\nid = \"f\"\nallow_from = [\"2001:db8:a::/48\"]\n";
    let s = setup(
        with_file(spk("", 1)),
        "trusted_proxies = [\"127.0.0.1/32\"]",
        feed,
    )
    .await;
    for (forwarded, status) in [
        ("2001:db8:a::3", 200),
        ("[2001:db8:a::3]:4711", 200),
        ("2001:db8:c::9, 2001:db8:a::3", 200),
        ("2001:db8:a::3, 2001:db8:c::9", 404),
        ("2001:db8:a::3, [2001:db8:c::9]:4444", 404),
        ("2001:db8:a::3, unknown", 404),
        ("2001:db8:a::3, ", 404),
        ("2001:db8:a::3, [2001:db8::1]:80", 404),
        ("", 404),
    ] {
        assert_eq!(s.get("/", forwarded).await.status(), status, "{forwarded}");
    }
    let url = format!("{}/?arch=geminilake&build=90080", s.base);
    let two = reqwest::Client::new()
        .get(url)
        .header("x-forwarded-for", "2001:db8:a::3")
        .header("x-forwarded-for", "2001:db8:c::9");
    assert_eq!(
        two.send().await.unwrap().status(),
        404,
        "the last header counts"
    );
}

#[tokio::test]
async fn a_package_changed_after_the_check_is_not_delivered() {
    let s = setup(with_file(spk("", 1)), "", FEED).await;
    let link = s.link().await;
    assert_eq!(
        reqwest::get(&link)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .len(),
        spk("", 1).len()
    );
    *s.backend.file.lock().unwrap() = spk("", 2);
    let changed = reqwest::get(&link).await.unwrap().bytes().await;
    assert!(changed.is_err(), "same size, other content");
    s.backend.file.lock().unwrap().push(0);
    assert!(
        reqwest::get(&link).await.unwrap().bytes().await.is_err(),
        "longer"
    );
    s.backend.file.lock().unwrap().truncate(5000);
    assert!(
        reqwest::get(&link).await.unwrap().bytes().await.is_err(),
        "shorter"
    );
}

#[tokio::test]
async fn a_package_that_is_not_what_the_registry_states_is_not_offered() {
    let backend = with_file(spk("", 1));
    *backend.stated.lock().unwrap() = Some("0".repeat(64));
    assert!(setup(backend, "", FEED).await.packages().await.is_empty());
}

#[tokio::test]
async fn the_token_stays_with_its_server() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let other = listen(Router::new().fallback(move |headers: HeaderMap| {
        let log = Arc::clone(&log);
        async move {
            log.lock()
                .unwrap()
                .push(headers.contains_key("authorization"));
            spk("", 1).into_response()
        }
    }))
    .await;
    // Listing: a redirect to another server is refused.
    let backend = with_file(spk("", 1));
    *backend.redirect_api.lock().unwrap() = Some(format!("{other}/x"));
    assert!(setup(backend, "", FEED).await.packages().await.is_empty());
    assert!(seen.lock().unwrap().is_empty());
    // Files: allowed, but without the token.
    let backend = with_file(spk("", 1));
    *backend.redirect_files.lock().unwrap() = Some(format!("{other}/x"));
    assert_eq!(setup(backend, "", FEED).await.packages().await.len(), 1);
    assert_eq!(*seen.lock().unwrap(), [false]);
}

#[tokio::test]
async fn one_client_cannot_take_all_downloads() {
    let s = setup(
        with_file(spk("", 1)),
        "trusted_proxies = [\"127.0.0.1/32\"]",
        FEED,
    )
    .await;
    let link = s.link().await;
    s.backend.stall.store(true, Ordering::SeqCst);
    let client = reqwest::Client::new();
    let from = |ip: &'static str| client.get(&link).header("x-forwarded-for", ip).send();
    let mut open = Vec::new();
    for _ in 0..4 {
        open.push(from("2001:db8:c:1::1").await.unwrap());
        assert_eq!(open.last().unwrap().status(), 200);
    }
    assert_eq!(from("2001:db8:c:1::1").await.unwrap().status(), 503);
    assert_eq!(
        from("2001:db8:c:2::1").await.unwrap().status(),
        200,
        "others are still served"
    );
}

#[tokio::test]
async fn texts_of_packages_stay_texts() {
    let extra = "displayname=\"<script>alert(1)</script>\"\n";
    let s = setup(with_file(spk(extra, 1)), "", FEED).await;
    let page = reqwest::Client::new()
        .get(&s.base)
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    let policy = page.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(policy.contains("default-src 'none'") && !policy.contains("unsafe"));
    let html = page.text().await.unwrap();
    assert!(!html.contains("<script>") && html.contains("&lt;script&gt;"));
}

#[tokio::test]
async fn oversized_and_unusual_requests_are_refused() {
    let s = setup(with_file(spk("", 1)), "", FEED).await;
    let long = format!("/{}", "a".repeat(2000));
    assert_eq!(s.get(&long, "").await.status(), 414);
    let client = reqwest::Client::new();
    let big = client
        .post(&s.base)
        .body(vec![b'a'; 64 * 1024])
        .send()
        .await
        .unwrap();
    assert_eq!(big.status(), 413);
    for method in ["PUT", "DELETE", "PATCH", "OPTIONS", "TRACE"] {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        assert_eq!(
            client
                .request(method, &s.base)
                .send()
                .await
                .unwrap()
                .status(),
            405
        );
    }
    for path in [
        "/%2e%2e/%2e%2e/etc/passwd",
        "/_spkfeed/icon/f/..%2f..%2fsigning.key",
        "/_spkfeed/dl/f/x/y",
    ] {
        assert_eq!(s.get(path, "").await.status(), 404, "{path}");
    }
}

#[tokio::test]
async fn a_private_feed_looks_like_nothing() {
    let feed = "[[feed]]\nid = \"f\"\nsecret_file = \"{dir}/long\"\n";
    let s = setup(with_file(spk("", 1)), "", feed).await;
    assert_eq!(s.get("/0123456789abcdef01234567", "").await.status(), 200);
    let nothing = s.get("/nothing-here", "").await.text().await.unwrap();
    for path in [
        "/",
        "/0123456789abcdef01234568",
        "/0123456789abcdef0123456",
        "/0123456789abcdef01234567/x",
    ] {
        let response = s.get(path, "").await;
        assert_eq!(response.status(), 404, "{path}");
        assert_eq!(response.text().await.unwrap(), nothing);
    }
}

#[tokio::test]
async fn guessing_is_slowed_down() {
    let text_limit = "[[feed]]\nid = \"f\"\nsecret_file = \"{dir}/long\"\n";
    config::set_secret_dirs(vec![std::env::temp_dir()]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("long"), "0123456789abcdef01234567").unwrap();
    let text = format!("[limits]\nrequests_per_minute = 20\n[cache]\npersist = false\n[[source]]\nid = \"d\"\nkind = \"directory\"\npath = \"{d}\"\n{text_limit}", d = dir.path().display())
        .replace("{dir}", &dir.path().display().to_string());
    let base = listen(App::new(Config::parse(&text).unwrap()).unwrap().router()).await;
    let refused = AtomicUsize::new(0);
    for i in 0..40 {
        if reqwest::get(format!("{base}/guess{i}"))
            .await
            .unwrap()
            .status()
            == 429
        {
            refused.fetch_add(1, Ordering::SeqCst);
        }
    }
    assert!(refused.load(Ordering::SeqCst) >= 18);
}

#[test]
fn weak_secrets_are_refused() {
    config::set_secret_dirs(vec![std::env::temp_dir()]);
    let dir = tempfile::tempdir().unwrap();
    for (text, good) in [
        ("short", false),
        ("with/slash/and/long/enough/0", false),
        ("0123456789abcdef01234567", true),
    ] {
        std::fs::write(dir.path().join("x"), text).unwrap();
        assert_eq!(
            config::read_strong_secret(&dir.path().join("x")).is_ok(),
            good,
            "{text}"
        );
    }
}

#[tokio::test]
async fn repositories_without_releases_are_not_asked() {
    let rest = format!(
        "[[source]]\nid = \"w\"\nkind = \"forgejo-releases\"\nbase_url = \"{{url}}\"\nrepos = [\"w/*\"]\n{FEED}"
    );
    let s = setup(with_file(spk("", 1)), "", &rest).await;
    assert_eq!(*s.backend.asked.lock().unwrap(), ["full"]);
}
