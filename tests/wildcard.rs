//! `owner/*` on a Forgejo whose token may not do everything.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use spkfeed::App;
use spkfeed::config::{self, Config};

fn spk(package: &str) -> Vec<u8> {
    let info = format!(
        "package=\"{package}\"\nversion=\"1-1\"\narch=\"noarch\"\nos_min_ver=\"7.0-40000\"\n"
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

#[derive(Clone, Copy, PartialEq)]
enum Paging {
    Link,
    Total,
    Size,
}

struct Forgejo {
    orgs: u16,
    users: u16,
    search: u16,
    /// Items per page at most, whatever is asked for.
    page: usize,
    paging: Paging,
    repos: Mutex<Vec<(String, u64, bool)>>,
    asked: Mutex<Vec<String>>,
}

impl Forgejo {
    fn new(orgs: u16, users: u16, search: u16) -> Self {
        let repo = |n: &str, releases, archived| (n.to_owned(), releases, archived);
        Self {
            orgs,
            users,
            search,
            page: 50,
            paging: Paging::Link,
            repos: Mutex::new(vec![
                repo("Me/app", 1, false),
                repo("Me/empty", 0, false),
                repo("Me/old", 1, true),
                repo("Meanwhile/app", 1, false),
                repo("other/app", 1, false),
            ]),
            asked: Mutex::default(),
        }
    }
}

async fn answer(State(f): State<Arc<Forgejo>>, headers: HeaderMap, uri: Uri) -> Response {
    let path = uri.path().to_owned();
    if headers[header::AUTHORIZATION] != "token t0k" {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(name) = path.strip_prefix("/attachments/") {
        return spk(name).into_response();
    }
    let query = uri.query().unwrap_or_default();
    f.asked.lock().unwrap().push(path.clone());
    let number = |key: &str| {
        query
            .split('&')
            .find_map(|p| p.strip_prefix(key))
            .and_then(|v| v.parse::<usize>().ok())
    };
    if path.ends_with("/releases") {
        let name = path
            .split('/')
            .skip(4)
            .take(2)
            .collect::<Vec<_>>()
            .join("-");
        return axum::Json(json!([{"tag_name": "v", "assets": [{"id": 1, "name": "a.spk", "size": spk(&name).len(), "uuid": name}]}])).into_response();
    }
    let search = path == "/api/v1/repos/search";
    let status = if path.contains("/orgs/") {
        f.orgs
    } else if search {
        f.search
    } else {
        f.users
    };
    if status != 200 {
        return StatusCode::from_u16(status).unwrap().into_response();
    }
    let all: Vec<Value> = f.repos.lock().unwrap().iter()
        .filter(|(name, ..)| search || name.starts_with("Me/"))
        .map(|(name, releases, archived)| json!({"full_name": name, "release_counter": releases, "archived": archived}))
        .collect();
    let page = number("page=").unwrap_or(1);
    let size = number("limit=").unwrap_or(30).min(f.page);
    let part: Vec<Value> = all
        .iter()
        .skip((page - 1) * size)
        .take(size)
        .cloned()
        .collect();
    let more = page * size < all.len();
    let body = if search {
        json!({"ok": true, "data": part})
    } else {
        json!(part)
    };
    let mut response = axum::Json(body).into_response();
    let set = |r: &mut Response, name: &'static str, value: String| {
        r.headers_mut().insert(name, value.parse().unwrap());
    };
    match f.paging {
        Paging::Link if all.len() > size => {
            let rel = if more { "next" } else { "prev" };
            set(
                &mut response,
                "link",
                format!("<http://x/?page=9>; rel=\"{rel}\",<http://x/?page=1>; rel=\"first\""),
            );
        }
        Paging::Total => set(&mut response, "x-total-count", all.len().to_string()),
        _ => {}
    }
    response
}

async fn listen(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    format!("http://{addr}")
}

struct Run {
    app: Arc<App>,
    base: String,
    forgejo: Arc<Forgejo>,
    _dir: tempfile::TempDir,
}

async fn run(forgejo: Forgejo, token: &str) -> Run {
    config::set_secret_dirs(vec![std::env::temp_dir()]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("t"), token).unwrap();
    let forgejo = Arc::new(forgejo);
    let url = listen(
        Router::new()
            .fallback(answer)
            .with_state(Arc::clone(&forgejo)),
    )
    .await;
    let text = format!(
        "[cache]\npersist = false\nmax_age = \"off\"\nrecheck = []\n[[source]]\nid = \"s\"\nkind = \"forgejo-releases\"\nbase_url = \"{url}\"\nrepos = [\"me/*\"]\ntoken_file = \"{}/t\"\n[[feed]]\nid = \"f\"\n",
        dir.path().display()
    );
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
    Run {
        app,
        base,
        forgejo,
        _dir: dir,
    }
}

impl Run {
    async fn names(&self) -> Vec<String> {
        let url = format!("{}/?arch=geminilake&build=90080", self.base);
        let body: Value = reqwest::get(url).await.unwrap().json().await.unwrap();
        body["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["package"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Which lists were asked for, shortened.
    fn asked(&self) -> Vec<String> {
        let mut asked = self.forgejo.asked.lock().unwrap();
        asked.drain(..).map(|p| p.replace("/api/v1/", "")).collect()
    }
}

#[tokio::test]
async fn a_token_that_may_only_read_repositories_is_enough() {
    let r = run(Forgejo::new(403, 403, 200), "t0k").await;
    // Only the owner's repositories, whatever the capitalization, and only
    // those that have releases.
    assert_eq!(r.names().await, ["Me-app"]);
    assert_eq!(
        r.asked(),
        [
            "orgs/me/repos",
            "users/me/repos",
            "repos/search",
            "repos/Me/app/releases"
        ]
    );
    r.forgejo
        .repos
        .lock()
        .unwrap()
        .push(("Me/new".into(), 1, false));
    r.app.refresh();
    for _ in 0..200 {
        if r.names().await.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(r.names().await, ["Me-app", "Me-new"]);
    assert_eq!(r.asked()[0], "repos/search", "what worked is remembered");
}

#[tokio::test]
async fn direct_lists_are_preferred() {
    for (orgs, users, first) in [
        (200, 500, vec!["orgs/me/repos"]),
        (404, 200, vec!["orgs/me/repos", "users/me/repos"]),
        (403, 200, vec!["orgs/me/repos", "users/me/repos"]),
    ] {
        let r = run(Forgejo::new(orgs, users, 500), "t0k").await;
        assert_eq!(r.names().await, ["Me-app"], "{orgs} {users}");
        assert_eq!(r.asked()[..first.len()], first);
    }
}

#[tokio::test]
async fn small_pages_are_followed() {
    for paging in [Paging::Link, Paging::Total] {
        for (orgs, users) in [(403, 403), (200, 500)] {
            let mut forgejo = Forgejo::new(orgs, users, 200);
            forgejo.page = 7;
            forgejo.paging = paging;
            *forgejo.repos.lock().unwrap() =
                (0..40).map(|i| (format!("Me/r{i:02}"), 1, false)).collect();
            assert_eq!(run(forgejo, "t0k").await.names().await.len(), 40);
        }
    }
    // Without any statement a full page is the only sign that there is more.
    let mut forgejo = Forgejo::new(200, 500, 500);
    forgejo.paging = Paging::Size;
    *forgejo.repos.lock().unwrap() = (0..120)
        .map(|i| (format!("Me/r{i:03}"), 1, false))
        .collect();
    assert_eq!(run(forgejo, "t0k").await.names().await.len(), 120);
}

#[tokio::test]
async fn a_wrong_token_is_not_tried_elsewhere() {
    let r = run(Forgejo::new(200, 200, 200), "wrong").await;
    assert!(r.names().await.is_empty());
    let r = run(Forgejo::new(401, 200, 200), "t0k").await;
    assert!(r.names().await.is_empty());
    assert_eq!(r.asked(), ["orgs/me/repos"]);
    let r = run(Forgejo::new(403, 500, 200), "t0k").await;
    assert_eq!(
        r.asked(),
        ["orgs/me/repos", "users/me/repos"],
        "a fault is not a missing right"
    );
}

#[tokio::test]
async fn an_unknown_owner_is_an_error() {
    let r = run(Forgejo::new(404, 404, 200), "t0k").await;
    assert_eq!(r.asked(), ["orgs/me/repos", "users/me/repos"]);
    let r = run(Forgejo::new(403, 403, 403), "t0k").await;
    assert!(r.names().await.is_empty());
    assert_eq!(r.asked().len(), 3);
}
