//! Package Center loads an icon only when its link is the very one in the list
//! DSM has stored, and shows its own picture otherwise. So the links of icons
//! stay the same, however often the feed is asked.

use std::net::SocketAddr;
use std::path::Path;

use serde_json::Value;
use spkfeed::config::Config;
use spkfeed::sign::{self, Signer};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nicon";

fn spk() -> Vec<u8> {
    let info = b"package=\"demo\"\nversion=\"1.0-1\"\narch=\"noarch\"\nos_min_ver=\"7.0-40000\"\n";
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in [("INFO", info.as_slice()), ("PACKAGE_ICON_256.PNG", PNG)] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, data).unwrap();
    }
    builder.into_inner().unwrap()
}

fn config(dir: &Path, link_ttl: &str, secret: &str) -> Config {
    std::fs::write(dir.join("secret"), secret).unwrap();
    let d = dir.display();
    Config::parse(&format!(
        r#"
        [cache]
        dir = "{d}/cache"
        [limits]
        link_ttl = "{link_ttl}"
        [[source]]
        id = "files"
        kind = "directory"
        path = "{d}/packages"
        [[feed]]
        id = "feed"
        path = "/private"
        secret_file = "{d}/secret"
        "#
    ))
    .unwrap()
}

async fn package(base: &str, secret: &str) -> Option<Value> {
    let url = format!("{base}/private/{secret}?arch=r1000&major=7&minor=4&build=90080");
    let body: Value = reqwest::get(url).await.ok()?.json().await.ok()?;
    body["packages"].get(0).cloned()
}

async fn status(link: &str) -> u16 {
    reqwest::get(link).await.unwrap().status().as_u16()
}

#[tokio::test]
async fn links_of_icons_stay_the_same() {
    const FIRST: &str = "first-secret-long-enough-0123";
    const SECOND: &str = "second-secret-long-enough-0123";
    let dir = tempfile::tempdir().unwrap();
    spkfeed::config::set_secret_dirs(vec![std::env::temp_dir()]);
    std::fs::create_dir(dir.path().join("packages")).unwrap();
    std::fs::write(dir.path().join("packages/demo.spk"), spk()).unwrap();
    let app = spkfeed::App::new(config(dir.path(), "7d", FIRST)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let service = app
        .router()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let before = loop {
        match package(&base, FIRST).await {
            Some(found) => break found,
            None => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    };

    // Another expiry, as after an hour: new download links, the same icons.
    app.reload(config(dir.path(), "9d", FIRST)).await.unwrap();
    let after = package(&base, FIRST).await.unwrap();
    assert_ne!(after["link"], before["link"]);
    assert_eq!(after["thumbnail"], before["thumbnail"]);
    assert_eq!(after["thumbnail_retina"], before["thumbnail_retina"]);
    let icon = after["thumbnail"][0].as_str().unwrap();
    assert_eq!(status(icon).await, 200);

    // Still signed.
    let (plain, _) = icon.split_once('?').unwrap();
    assert_eq!(status(&format!("{plain}?s=AAAA")).await, 403);
    assert_eq!(status(plain).await, 404);

    // Links of earlier versions, which a device may have stored, work until they expire.
    let signer = Signer::load_or_create(&dir.path().join("cache/signing.key")).unwrap();
    let id = plain
        .rsplit('/')
        .next()
        .unwrap()
        .strip_suffix(".png")
        .unwrap();
    let old = |expires: u64| {
        let sig = signer.sign(&["icon", "feed", id], expires);
        format!("{plain}?e={expires}&s={sig}")
    };
    assert_eq!(status(&old(sign::now() + 60)).await, 200);
    assert_eq!(status(&old(sign::now() - 60)).await, 403);

    // A new address of the feed ends the links of the old one.
    app.reload(config(dir.path(), "9d", SECOND)).await.unwrap();
    assert_eq!(status(icon).await, 403);
    let renewed = package(&base, SECOND).await.unwrap();
    assert_eq!(status(renewed["thumbnail"][0].as_str().unwrap()).await, 200);
}
