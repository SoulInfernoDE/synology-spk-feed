//! Nothing happens without a reason, and what happens is applied live.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};
use spkfeed::config::Config;
use spkfeed::{App, Reload};

fn spk(package: &str) -> Vec<u8> {
    let info = format!(
        "package=\"{package}\"\nversion=\"1-1\"\narch=\"noarch\"\nos_min_ver=\"7.0-40000\"\n"
    );
    let png = b"\x89PNG\r\n\x1a\nicon".as_slice();
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in [("INFO", info.as_bytes()), ("PACKAGE_ICON.PNG", png)] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, data).unwrap();
    }
    builder.into_inner().unwrap()
}

/// A backend that counts what it is asked.
#[derive(Default)]
struct Backend {
    packages: Mutex<Vec<&'static str>>,
    lists: AtomicUsize,
    downloads: AtomicUsize,
    broken: std::sync::atomic::AtomicBool,
    truncate: std::sync::atomic::AtomicBool,
}

async fn answer(State(b): State<Arc<Backend>>, uri: Uri) -> Response {
    if b.broken.load(Ordering::SeqCst) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if let Some(name) = uri.path().strip_prefix("/attachments/") {
        b.downloads.fetch_add(1, Ordering::SeqCst);
        let mut data = spk(name);
        if b.truncate.load(Ordering::SeqCst) {
            data.truncate(1536);
        }
        return data.into_response();
    }
    b.lists.fetch_add(1, Ordering::SeqCst);
    let assets: Vec<Value> = b
        .packages
        .lock()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, n)| json!({"id": i, "name": format!("{n}.spk"), "size": spk(n).len(), "uuid": n}))
        .collect();
    axum::Json(json!([{"tag_name": "v1", "assets": assets}])).into_response()
}

async fn listen(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    format!("http://{addr}")
}

struct Setup {
    dir: tempfile::TempDir,
    backend: Arc<Backend>,
    url: String,
    app: Arc<App>,
    base: String,
}

impl Setup {
    fn text(dir: &Path, url: &str, cache: &str, feeds: &str) -> String {
        format!(
            "[limits]\nrequests_per_minute = 100000\n[cache]\ndir = \"{d}/cache\"\n{cache}\n[webhook]\nsecret_file = \"{d}/hook\"\n[[source]]\nid = \"s\"\nkind = \"forgejo-releases\"\nbase_url = \"{url}\"\nrepos = [\"o/r\"]\n{feeds}",
            d = dir.display()
        )
    }

    async fn new(cache: &str) -> Self {
        spkfeed::config::set_secret_dirs(vec![std::env::temp_dir()]);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("hook"), "hook-secret-long-enough-0").unwrap();
        let backend = Arc::new(Backend::default());
        backend.packages.lock().unwrap().push("one");
        let url = listen(
            Router::new()
                .fallback(answer)
                .with_state(Arc::clone(&backend)),
        )
        .await;
        let config = Config::parse(&Self::text(dir.path(), &url, cache, FEED)).unwrap();
        let app = App::new(config).unwrap();
        let base = listen(app.router()).await;
        let setup = Self {
            dir,
            backend,
            url,
            app,
            base,
        };
        setup
            .wait(|s| async move { s.names("/").await == ["one"] })
            .await;
        setup
    }

    async fn wait<'a, F: Future<Output = bool>>(&'a self, check: impl Fn(&'a Self) -> F) {
        for _ in 0..200 {
            if check(self).await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("condition not reached");
    }

    async fn feed(&self, path: &str) -> reqwest::Response {
        reqwest::get(format!("{}{path}?arch=geminilake&build=90080", self.base))
            .await
            .unwrap()
    }

    async fn names(&self, path: &str) -> Vec<String> {
        let body: Value = self.feed(path).await.json().await.unwrap_or_default();
        let list = body["packages"].as_array().cloned().unwrap_or_default();
        list.iter()
            .map(|p| p["package"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn hook(&self) {
        let mut mac =
            hmac::Hmac::<sha2::Sha256>::new_from_slice(b"hook-secret-long-enough-0").unwrap();
        mac.update(b"{}");
        let signature = hex::encode(mac.finalize().into_bytes());
        let request = reqwest::Client::new().post(format!("{}/hooks/refresh", self.base));
        let response = request
            .header("x-forgejo-signature", signature)
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 204);
    }

    fn lists(&self) -> usize {
        self.backend.lists.load(Ordering::SeqCst)
    }

    /// Path, size and modification time of everything in the cache folder.
    fn cache(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut open = vec![self.dir.path().join("cache")];
        while let Some(dir) = open.pop() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let meta = entry.metadata().unwrap();
                found.push(format!(
                    "{:?} {} {:?}",
                    entry.path(),
                    meta.len(),
                    meta.modified().unwrap()
                ));
                if meta.is_dir() {
                    open.push(entry.path());
                }
            }
        }
        found.sort();
        found
    }
}

const FEED: &str = "[[feed]]\nid = \"f\"\n";
const QUIET: &str = "max_age = \"off\"\nrecheck = []";

#[tokio::test]
async fn nothing_is_asked_or_written_without_a_reason() {
    let s = Setup::new(QUIET).await;
    let (lists, cache) = (s.lists(), s.cache());
    for _ in 0..50 {
        assert_eq!(s.names("/").await, ["one"]);
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        s.lists(),
        lists,
        "devices that ask do not cause backend requests"
    );
    s.hook().await;
    s.wait(|s| async move { s.lists() > lists }).await;
    assert_eq!(s.backend.downloads.load(Ordering::SeqCst), 1);
    assert_eq!(
        s.cache(),
        cache,
        "an unchanged backend changes nothing on disk"
    );
}

#[tokio::test]
async fn icons_and_feed_do_not_need_the_disk() {
    let s = Setup::new(QUIET).await;
    let body: Value = s.feed("/").await.json().await.unwrap();
    std::fs::remove_dir_all(s.dir.path().join("cache")).unwrap();
    let icon = body["packages"][0]["thumbnail"][0].as_str().unwrap();
    assert_eq!(reqwest::get(icon).await.unwrap().status(), 200);
    assert_eq!(s.names("/").await, ["one"]);
}

#[tokio::test]
async fn memory_only_mode_writes_nothing() {
    let s = Setup::new("persist = false\nmax_age = \"off\"").await;
    assert!(s.cache().is_empty());
}

#[tokio::test]
async fn a_file_attached_after_the_announcement_is_found() {
    let s = Setup::new("max_age = \"off\"\nrecheck = [\"5s\"]").await;
    let before = s.lists();
    s.hook().await;
    s.wait(|s| async move { s.lists() > before }).await;
    s.backend.packages.lock().unwrap().push("two");
    s.wait(|s| async move { s.names("/").await == ["one", "two"] })
        .await;
}

#[tokio::test]
async fn an_old_index_is_refreshed_once_for_many_devices() {
    let s = Setup::new("max_age = \"2s\"\nrecheck = []").await;
    tokio::time::sleep(Duration::from_millis(2200)).await;
    s.backend.packages.lock().unwrap().push("two");
    let before = s.lists();
    assert_eq!(s.feed("/wrong").await.status(), 404);
    assert_eq!(s.lists(), before, "a wrong path must not cause work");
    futures_util::future::join_all((0..30).map(|_| s.feed("/"))).await;
    assert_eq!(s.lists(), before + 1);
    assert_eq!(s.names("/").await, ["one", "two"]);
}

#[tokio::test]
async fn cut_off_downloads_are_not_offered_and_are_tried_again() {
    let s = Setup::new(QUIET).await;
    s.backend.truncate.store(true, Ordering::SeqCst);
    s.backend.packages.lock().unwrap().push("two");
    let before = s.lists();
    s.hook().await;
    s.wait(|s| async move { s.lists() > before }).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.names("/").await, ["one"]);
    let downloads = s.backend.downloads.load(Ordering::SeqCst);
    let before = s.lists();
    s.hook().await;
    s.wait(|s| async move { s.lists() > before }).await;
    assert_eq!(
        s.backend.downloads.load(Ordering::SeqCst),
        downloads,
        "not hammered"
    );
}

#[tokio::test]
async fn configuration_is_replaced_while_running() {
    let s = Setup::new(QUIET).await;
    let parse = |url: &str, feeds: &str| {
        Config::parse(&Setup::text(s.dir.path(), url, QUIET, feeds)).unwrap()
    };
    assert_eq!(
        s.app.reload(parse(&s.url, FEED)).await,
        Ok(Reload::Unchanged)
    );

    // A new feed: applied without asking the backend.
    let before = s.lists();
    let two = format!("{FEED}[[feed]]\nid = \"g\"\npath = \"/more\"\n");
    assert_eq!(s.app.reload(parse(&s.url, &two)).await, Ok(Reload::Applied));
    assert_eq!(s.names("/more").await, ["one"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.lists(), before);

    // A secret that is missing: refused, the running one stays.
    let bad = format!(
        "{FEED}[[feed]]\nid = \"h\"\npath = \"/x\"\nsecret_file = \"{}/none\"\n",
        s.dir.path().display()
    );
    assert!(s.app.reload(parse(&s.url, &bad)).await.is_err());
    assert_eq!(s.names("/more").await, ["one"]);

    // The backend is down: what was there stays there.
    s.backend.broken.store(true, Ordering::SeqCst);
    assert_eq!(s.app.reload(parse(&s.url, FEED)).await, Ok(Reload::Applied));
    assert_eq!(s.names("/").await, ["one"]);
    assert_eq!(s.feed("/more").await.status(), 404);

    // Another server under the same id never gets the packages of the old one.
    assert_eq!(
        s.app.reload(parse("http://127.0.0.1:9", FEED)).await,
        Ok(Reload::Applied)
    );
    assert!(s.names("/").await.is_empty());

    // What only a restart can change.
    let text = Setup::text(s.dir.path(), &s.url, "persist = false", FEED);
    assert!(s.app.reload(Config::parse(&text).unwrap()).await.is_err());
}

#[tokio::test]
async fn a_rotated_token_is_noticed() {
    let s = Setup::new(QUIET).await;
    std::fs::write(s.dir.path().join("hook"), "another-secret-long-enough").unwrap();
    let config = Config::parse(&Setup::text(s.dir.path(), &s.url, QUIET, FEED)).unwrap();
    assert_eq!(s.app.reload(config).await, Ok(Reload::Applied));
}

#[tokio::test]
async fn folders_report_changes_themselves() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("spk")).unwrap();
    std::fs::write(dir.path().join("spk/a.spk"), spk("a")).unwrap();
    let d = dir.path().display();
    let text = format!(
        "[cache]\npersist = false\nmax_age = \"off\"\n[[source]]\nid = \"d\"\nkind = \"directory\"\npath = \"{d}/spk\"\n{FEED}"
    );
    let app = App::new(Config::parse(&text).unwrap()).unwrap();
    let base = listen(app.router()).await;
    let names = || async {
        let url = format!("{base}/?arch=geminilake&build=90080");
        let body: Value = reqwest::get(url).await.unwrap().json().await.unwrap();
        body["packages"].as_array().unwrap().len()
    };
    for (file, expected) in [("", 1), ("b.spk", 2), ("sub/c.spk", 3)] {
        if file.contains('/') {
            std::fs::create_dir(dir.path().join("spk/sub")).unwrap();
        }
        if !file.is_empty() {
            std::fs::write(
                dir.path().join("spk").join(file),
                spk(&file.replace('/', "-")),
            )
            .unwrap();
        }
        let mut found = 0;
        for _ in 0..160 {
            found = names().await;
            if found == expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(found, expected, "{file}");
    }
}

#[tokio::test]
async fn packages_stay_while_the_backend_is_down() {
    let s = Setup::new(QUIET).await;
    s.backend.broken.store(true, Ordering::SeqCst);
    s.hook().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(s.names("/").await, ["one"]);
    s.backend.broken.store(false, Ordering::SeqCst);
    s.backend.packages.lock().unwrap().push("two");
    s.hook().await;
    s.wait(|s| async move { s.names("/").await == ["one", "two"] })
        .await;
}
