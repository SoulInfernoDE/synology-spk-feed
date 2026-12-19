//! A source that could not be read is tried again on its own, and a change of
//! the settings does not cut off reading the sources.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::json;
use spkfeed::config::Config;

fn spk(package: &str) -> Vec<u8> {
    let info = format!(
        "package=\"{package}\"\nversion=\"1.0-1\"\narch=\"noarch\"\nos_min_ver=\"7.0-40000\"\n"
    );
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

#[derive(Default)]
struct Backend {
    down: AtomicBool,
    slow: AtomicBool,
    /// Listings of o/flaky and o/steady.
    asked: [AtomicUsize; 2],
}

/// A Forgejo with the repositories o/flaky, which can be down, and o/steady.
async fn backend(state: Arc<Backend>) -> SocketAddr {
    let listing = |index: usize, uuid: &'static str, state: Arc<Backend>| {
        get(move || {
            let state = Arc::clone(&state);
            async move {
                state.asked[index].fetch_add(1, Ordering::SeqCst);
                if state.slow.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                if index == 0 && state.down.load(Ordering::SeqCst) {
                    return StatusCode::BAD_GATEWAY.into_response();
                }
                let file = json!({"id": 1, "name": format!("{uuid}.spk"), "size": spk(uuid).len(), "uuid": uuid});
                axum::Json(json!([{"tag_name": "v1", "assets": [file]}])).into_response()
            }
        })
    };
    let app = Router::new()
        .route(
            "/api/v1/repos/o/flaky/releases",
            listing(0, "flaky", Arc::clone(&state)),
        )
        .route(
            "/api/v1/repos/o/steady/releases",
            listing(1, "steady", state),
        )
        .route("/attachments/flaky", get(|| async { spk("flaky") }))
        .route("/attachments/steady", get(|| async { spk("steady") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

fn config(backend: SocketAddr, dir: &std::path::Path, beta: &str) -> Config {
    Config::parse(&format!(
        r#"
        [cache]
        dir = "{}"
        [[source]]
        id = "flaky"
        kind = "forgejo-releases"
        base_url = "http://{backend}"
        repos = ["o/flaky"]
        [[source]]
        id = "steady"
        kind = "forgejo-releases"
        base_url = "http://{backend}"
        repos = ["o/steady"]
        [[feed]]
        id = "feed"
        path = "/"
        beta = "{beta}"
        "#,
        dir.display()
    ))
    .unwrap()
}

/// Waits until the index holds exactly these packages.
async fn until(app: &spkfeed::App, wanted: &[&str]) -> bool {
    for _ in 0..100 {
        let mut found = app.packages().await;
        found.sort();
        if found == wanted {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test]
async fn a_failed_source_is_tried_again_without_a_request() {
    let state = Arc::new(Backend::default());
    state.down.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let config = config(backend(Arc::clone(&state)).await, dir.path(), "channel");
    let app = spkfeed::App::with_retry(config, Duration::from_millis(200)).unwrap();
    assert!(until(&app, &["steady"]).await);
    // Back again, for example the network after the NAS has started.
    state.down.store(false, Ordering::SeqCst);
    assert!(until(&app, &["flaky", "steady"]).await);
    // Only the source that failed was asked again, and it is left alone now.
    let asked = state.asked[0].load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(state.asked[0].load(Ordering::SeqCst), asked);
    assert_eq!(state.asked[1].load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failed_source_is_tried_again_after_other_settings_changed() {
    let state = Arc::new(Backend::default());
    state.down.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let address = backend(Arc::clone(&state)).await;
    let before = config(address, dir.path(), "channel");
    let app = spkfeed::App::with_retry(before, Duration::from_millis(400)).unwrap();
    assert!(until(&app, &["steady"]).await);
    app.reload(config(address, dir.path(), "always"))
        .await
        .unwrap();
    state.down.store(false, Ordering::SeqCst);
    assert!(until(&app, &["flaky", "steady"]).await);
    assert_eq!(state.asked[1].load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn settings_changed_while_reading_do_not_lose_packages() {
    let state = Arc::new(Backend::default());
    state.slow.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let address = backend(Arc::clone(&state)).await;
    let app = spkfeed::App::new(config(address, dir.path(), "channel")).unwrap();
    // The sources take a second each; the second save comes in between.
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.reload(config(address, dir.path(), "always"))
        .await
        .unwrap();
    assert!(until(&app, &["flaky", "steady"]).await);
}

#[tokio::test]
async fn a_refresh_asked_for_reads_at_once_and_reports_back() {
    let state = Arc::new(Backend::default());
    let dir = tempfile::tempdir().unwrap();
    let config = config(backend(Arc::clone(&state)).await, dir.path(), "channel");
    let store = spkfeed::build_store(&config).unwrap();
    let indexer = spkfeed::build_indexer(&config, store).unwrap();
    let path = dir.path().join("status.json");
    indexer.set_status_file(path.clone());
    let status =
        || -> serde_json::Value { serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() };
    indexer.refresh().await;
    let before = status();
    assert!(before["answered"].is_null());
    // Nothing new: the sources are asked again, and the request is named.
    indexer.refresh_now("first").await;
    assert_eq!(state.asked[0].load(Ordering::SeqCst), 2);
    let after = status();
    assert_eq!(after["answered"], "first");
    assert_eq!(after["changed"], before["changed"]);
    assert_eq!(after["packages"], before["packages"]);
    // A failure is reported as well, and a later read keeps the answer.
    state.down.store(true, Ordering::SeqCst);
    indexer.refresh_now("second").await;
    let failed = status();
    assert_eq!(failed["answered"], "second");
    assert!(failed["sources"][0]["error"].is_string(), "{failed}");
    state.down.store(false, Ordering::SeqCst);
    indexer.refresh().await;
    let recovered = status();
    assert_eq!(recovered["answered"], "second");
    assert!(recovered["sources"][0]["error"].is_null(), "{recovered}");
}

#[tokio::test]
async fn a_refresh_asked_for_survives_changed_settings() {
    let state = Arc::new(Backend::default());
    let dir = tempfile::tempdir().unwrap();
    let address = backend(Arc::clone(&state)).await;
    let app = spkfeed::App::new(config(address, dir.path(), "channel")).unwrap();
    assert!(until(&app, &["flaky", "steady"]).await);
    state.slow.store(true, Ordering::SeqCst);
    let asking = Arc::clone(&app);
    let asked = tokio::spawn(async move { asking.refresh_now("x").await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = state.asked[1].load(Ordering::SeqCst);
    app.reload(config(address, dir.path(), "always"))
        .await
        .unwrap();
    asked.await.unwrap();
    // The read of the old configuration and one of the new one.
    assert!(state.asked[1].load(Ordering::SeqCst) >= before + 2);
}
