//! HTTP front end: the package feeds, signed downloads and icons, health and
//! webhook endpoints, plus the protections every public service needs.

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use futures_util::{StreamExt, TryStreamExt};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use ipnet::IpNet;
use sha2::{Digest as _, Sha256};
use tokio::sync::Semaphore;
use tokio_util::io::ReaderStream;

use crate::catalog::{Entry, Indexer};
use crate::config::{self, BetaPolicy, Config, DownloadMode};
use crate::feed::{self, Device, Links, QueryError};
use crate::i18n;
use crate::sign::{self, Signer};
use crate::source::{Fetch, encode};
use crate::t;

/// Reserved prefix for links spkfeed generates itself.
pub const PREFIX: &str = "/_spkfeed";

pub struct FeedRuntime {
    pub id: String,
    pub path: String,
    pub secret: Option<String>,
    pub allow_from: Vec<IpNet>,
    pub beta: BetaPolicy,
    pub sources: Option<BTreeSet<usize>>,
}

pub struct AppState {
    pub indexer: Arc<Indexer>,
    pub feeds: Vec<FeedRuntime>,
    pub signer: Arc<Signer>,
    pub public_urls: Vec<reqwest::Url>,
    pub trusted_proxies: Vec<IpNet>,
    pub tls: bool,
    pub hsts: bool,
    pub link_ttl: Duration,
    pub webhook_secret: Option<String>,
    pub requests: DefaultKeyedRateLimiter<IpAddr>,
    pub downloads: DefaultKeyedRateLimiter<IpAddr>,
    pub download_slots: Arc<Semaphore>,
    pub downloads_per_client: usize,
    pub active: Mutex<HashMap<IpAddr, usize>>,
}

impl AppState {
    pub fn new(
        config: &Config,
        indexer: Arc<Indexer>,
        signer: Arc<Signer>,
    ) -> Result<Self, config::ConfigError> {
        let source_index = |id: &str| indexer.sources.iter().position(|s| s.id == id);
        let mut feeds = Vec::new();
        for feed in &config.feeds {
            feeds.push(FeedRuntime {
                id: feed.id.clone(),
                path: config::normalize_path(&feed.path),
                secret: feed
                    .secret_file
                    .as_deref()
                    .map(config::read_strong_secret)
                    .transpose()?,
                allow_from: feed.allow_from.clone(),
                beta: feed.beta,
                sources: (!feed.sources.is_empty()).then(|| {
                    feed.sources
                        .iter()
                        .filter_map(|s| source_index(s))
                        .collect()
                }),
            });
        }
        let per_minute = |n: u32| Quota::per_minute(NonZeroU32::new(n.max(1)).expect("non-zero"));
        Ok(Self {
            indexer,
            feeds,
            signer,
            public_urls: config
                .server
                .public_urls
                .iter()
                .filter_map(|u| reqwest::Url::parse(u).ok())
                .collect(),
            trusted_proxies: config.server.trusted_proxies.clone(),
            tls: config.server.tls.is_some(),
            hsts: config.server.hsts.unwrap_or(config.server.tls.is_some()),
            link_ttl: config.limits.link_ttl,
            webhook_secret: config
                .webhook
                .as_ref()
                .map(|w| config::read_strong_secret(&w.secret_file))
                .transpose()?,
            requests: RateLimiter::keyed(per_minute(config.limits.requests_per_minute)),
            downloads: RateLimiter::keyed(per_minute(config.limits.downloads_per_minute)),
            downloads_per_client: config.limits.downloads_per_client.max(1),
            active: Mutex::default(),
            download_slots: Arc::new(Semaphore::new(config.limits.concurrent_downloads.max(1))),
        })
    }
}

pub fn router(state: Arc<AppState>, webhook_path: Option<&str>) -> Router {
    let mut router = Router::new()
        .route("/healthz", get(healthz))
        .route(
            &format!("{PREFIX}/dl/{{feed}}/{{asset}}/{{name}}"),
            get(download),
        )
        .route(&format!("{PREFIX}/icon/{{feed}}/{{file}}"), get(icon));
    if let Some(path) = webhook_path {
        router = router.route(
            path,
            post(webhook).layer(axum::extract::DefaultBodyLimit::max(1024 * 1024)),
        );
    }
    router
        .fallback(feed_handler)
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            security_headers,
        ))
        .layer(middleware::from_fn(request_timeout))
        .with_state(state)
}

/// Clears rate-limiter entries of clients that went quiet, so memory stays bounded.
pub async fn housekeeping(state: Arc<AppState>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        state.requests.retain_recent();
        state.downloads.retain_recent();
        state.requests.shrink_to_fit();
        state.downloads.shrink_to_fit();
    }
}

const PAGE_STYLE: &str = "body{font-family:system-ui,sans-serif;max-width:46rem;margin:2rem auto;padding:0 1rem;line-height:1.5}code{background:#8882;padding:.1rem .3rem;border-radius:.2rem;word-break:break-all}table{border-collapse:collapse}td,th{padding:.2rem .8rem .2rem 0;text-align:left}@media(prefers-color-scheme:dark){body{background:#1b1b1b;color:#ddd}}";

async fn security_headers(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let set = |headers: &mut HeaderMap, name: HeaderName, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    set(headers, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(headers, header::REFERRER_POLICY, "no-referrer");
    set(headers, header::X_FRAME_OPTIONS, "DENY");
    let style_hash =
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(PAGE_STYLE.as_bytes()));
    set(
        headers,
        header::CONTENT_SECURITY_POLICY,
        &format!(
            "default-src 'none'; style-src 'sha256-{style_hash}'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
        ),
    );
    set(
        headers,
        HeaderName::from_static("permissions-policy"),
        "interest-cohort=()",
    );
    if state.hsts {
        set(
            headers,
            header::STRICT_TRANSPORT_SECURITY,
            "max-age=31536000",
        );
    }
    response
}

/// Gives up on requests that take too long to produce a response (slow
/// request bodies, stuck backends). Streaming a download is not limited.
async fn request_timeout(request: Request, next: Next) -> Response {
    match tokio::time::timeout(Duration::from_secs(60), next.run(request)).await {
        Ok(response) => response,
        Err(_) => error(StatusCode::GATEWAY_TIMEOUT, t!("http-timeout")),
    }
}

/// The client address, taking `X-Forwarded-For` only from trusted proxies.
fn client_ip(state: &AppState, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let peer = canonical(peer.ip());
    if !state.trusted_proxies.iter().any(|net| net.contains(&peer)) {
        return peer;
    }
    let values: Vec<&HeaderValue> = headers.get_all("x-forwarded-for").iter().collect();
    for value in values.into_iter().rev() {
        let Ok(text) = value.to_str() else {
            return peer;
        };
        // From right to left: the first address that is not one of our proxies
        // is the client. Anything unreadable ends the search, because whatever
        // is left of it could have been written by the client itself.
        for part in text.split(',').rev() {
            let Some(ip) = forwarded_address(part.trim()) else {
                return peer;
            };
            if !state.trusted_proxies.iter().any(|net| net.contains(&ip)) {
                return ip;
            }
        }
    }
    peer
}

/// An IPv4 or IPv6 address, with or without brackets and port.
fn forwarded_address(text: &str) -> Option<IpAddr> {
    let ip = text
        .parse::<IpAddr>()
        .ok()
        .or_else(|| text.parse::<SocketAddr>().ok().map(|a| a.ip()))
        .or_else(|| text.strip_prefix('[')?.strip_suffix(']')?.parse().ok())?;
    Some(canonical(ip))
}

fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

/// IPv6 clients are limited per /64, since one host usually owns the whole network.
fn rate_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            let mut segments = v6.segments();
            segments[4..].fill(0);
            IpAddr::V6(segments.into())
        }
        v4 => v4,
    }
}

fn error(status: StatusCode, message: String) -> Response {
    let body = serde_json::json!({ "error": message }).to_string();
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

fn too_many() -> Response {
    let mut response = error(StatusCode::TOO_MANY_REQUESTS, t!("http-rate-limited"));
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    response
}

fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, t!("http-not-found"))
}

async fn healthz(State(state): State<Arc<AppState>>) -> Response {
    let catalog = state.indexer.catalog().await;
    if catalog.refreshed.is_some() {
        (StatusCode::OK, [(header::CACHE_CONTROL, "no-store")], "ok").into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "starting").into_response()
    }
}

/// Finds the feed for a path: `<feed path>` or `<feed path>/<secret>`.
fn match_feed<'a>(state: &'a AppState, path: &str) -> Option<&'a FeedRuntime> {
    let path = config::normalize_path(path);
    state.feeds.iter().find(|feed| match &feed.secret {
        None => path == feed.path,
        Some(secret) => {
            let rest = if feed.path == "/" {
                path.strip_prefix('/')
            } else {
                path.strip_prefix(feed.path.as_str())
                    .and_then(|r| r.strip_prefix('/'))
            };
            rest.is_some_and(|r| sign::secrets_equal(r, secret))
        }
    })
}

fn allowed(feed: &FeedRuntime, ip: IpAddr) -> bool {
    feed.allow_from.is_empty() || feed.allow_from.iter().any(|net| net.contains(&ip))
}

/// Base URL for links: the configured public URL whose host matches the
/// request; for a request that came straight to spkfeed, its own host; for a
/// request through a proxy, the first public URL; else the request's host.
fn base_url(state: &AppState, headers: &HeaderMap, forwarded_ok: bool) -> String {
    link_base(&state.public_urls, state.tls, headers, forwarded_ok)
}

fn link_base(
    public_urls: &[reqwest::Url],
    tls: bool,
    headers: &HeaderMap,
    forwarded_ok: bool,
) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .filter(|h| {
            !h.is_empty()
                && h.len() <= 255
                && h.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
        });
    if let Some(host) = host {
        let bare = host.split(':').next().unwrap_or(host);
        if let Some(url) = public_urls.iter().find(|u| u.host_str() == Some(bare)) {
            return url.as_str().trim_end_matches('/').to_owned();
        }
    }
    // A proxy may have replaced the host with its own view of spkfeed; a
    // device that asked spkfeed directly can also download from where it asked
    // (for example Package Center on the same NAS while the first public URL
    // is a name on the internet).
    let proxied = [
        "x-forwarded-for",
        "x-forwarded-proto",
        "x-real-ip",
        "forwarded",
    ]
    .iter()
    .any(|name| headers.contains_key(*name));
    let own_scheme = if tls { "https" } else { "http" };
    if let (Some(host), false) = (host, proxied) {
        return format!("{own_scheme}://{host}");
    }
    if let Some(url) = public_urls.first() {
        return url.as_str().trim_end_matches('/').to_owned();
    }
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .filter(|v| forwarded_ok && matches!(*v, "http" | "https"))
        .unwrap_or(own_scheme);
    format!("{proto}://{}", host.unwrap_or("localhost"))
}

/// What the signature of an icon link covers. A new secret of the feed ends it.
fn icon_parts<'a>(feed: &'a FeedRuntime, id: &'a str) -> [&'a str; 4] {
    let secret = feed.secret.as_deref().unwrap_or_default();
    ["icon", &feed.id, id, secret]
}

fn links_for(state: &AppState, base: &str, feed: &FeedRuntime, entry: &Entry) -> Links {
    let expires = sign::expiry(state.link_ttl);
    let download_sig = state.signer.sign(&["dl", &feed.id, &entry.asset], expires);
    let icon = |id: &str| {
        // Without an expiry: Package Center shows an icon only while its link
        // equals the one in the list DSM has stored.
        let sig = state.signer.sign(&icon_parts(feed, id), sign::NEVER);
        format!("{base}{PREFIX}/icon/{}/{id}.png?s={sig}", feed.id)
    };
    let icon_72 = entry.meta.icon_72_id.as_deref().map(icon);
    let icon_256 = entry.meta.icon_256_id.as_deref().map(icon);
    Links {
        download: format!(
            "{base}{PREFIX}/dl/{}/{}/{}?e={expires}&s={download_sig}",
            feed.id,
            entry.asset,
            encode(&entry.artifact.file_name)
        ),
        icons: icon_72.iter().chain(icon_256.iter()).cloned().collect(),
        icon_retina: icon_256,
    }
}

async fn feed_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    if !matches!(method, Method::GET | Method::HEAD | Method::POST) {
        return error(StatusCode::METHOD_NOT_ALLOWED, t!("http-method"));
    }
    let ip = client_ip(&state, peer, &headers);
    if uri.path().len() > 1024 || uri.query().is_some_and(|q| q.len() > 2048) {
        return error(StatusCode::URI_TOO_LONG, t!("http-not-found"));
    }
    if state.requests.check_key(&rate_key(ip)).is_err() {
        return too_many();
    }
    let Some(feed) = match_feed(&state, uri.path()) else {
        return not_found();
    };
    if !allowed(feed, ip) {
        // Same answer as an unknown path: do not reveal that the feed exists.
        return not_found();
    }
    // Package Center uses GET; a POST form is accepted as well.
    let mut query: feed::Query = Query::<feed::Query>::try_from_uri(&uri)
        .map(|q| q.0)
        .unwrap_or_default();
    if method == Method::POST
        && let Ok(form) = serde_urlencoded::from_bytes::<feed::Query>(&body)
    {
        query = merge(query, form);
    }
    let device = match Device::from_query(&query) {
        Ok(device) => device,
        Err(QueryError::Missing) if wants_html(&headers) => {
            return info_page(&state, feed, &headers, &uri).await;
        }
        Err(QueryError::Missing) => {
            return error(StatusCode::BAD_REQUEST, t!("http-missing-params"));
        }
        Err(QueryError::Invalid(field)) => {
            return error(
                StatusCode::BAD_REQUEST,
                t!("http-invalid-param", name = field),
            );
        }
    };
    state.indexer.ensure_fresh().await;
    let catalog = state.indexer.catalog().await;
    let forwarded_ok = state
        .trusted_proxies
        .iter()
        .any(|net| net.contains(&canonical(peer.ip())));
    let base = base_url(&state, &headers, forwarded_ok);
    let packages: Vec<_> = feed::select(&catalog, feed.sources.as_ref(), &device, feed.beta)
        .iter()
        .map(|entry| feed::render_entry(entry, &device, links_for(&state, &base, feed, entry)))
        .collect();
    tracing::debug!(
        "{}",
        t!(
            "http-feed-served",
            feed = feed.id,
            platform = device.platform,
            build = device.build,
            count = packages.len()
        )
    );
    let body = serde_json::json!({ "packages": packages }).to_string();
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "private, max-age=60"),
        ],
        body,
    )
        .into_response()
}

fn merge(mut a: feed::Query, b: feed::Query) -> feed::Query {
    a.arch = a.arch.or(b.arch);
    a.build = a.build.or(b.build);
    a.major = a.major.or(b.major);
    a.language = a.language.or(b.language);
    a.unique = a.unique.or(b.unique);
    a.package_update_channel = a.package_update_channel.or(b.package_update_channel);
    a
}

fn wants_html(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/html"))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// A short page for people who open the feed address in a browser.
async fn info_page(
    state: &AppState,
    feed: &FeedRuntime,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
) -> Response {
    let lang = i18n::negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok()),
    );
    let base = base_url(state, headers, false);
    let address = format!("{base}{}", uri.path());
    let catalog = state.indexer.catalog().await;
    let mut rows = String::new();
    let mut seen = BTreeSet::new();
    for entry in catalog
        .entries
        .iter()
        .filter(|e| feed.sources.as_ref().is_none_or(|s| s.contains(&e.source)))
    {
        if seen.insert((
            entry.meta.package.clone(),
            entry.meta.version.clone(),
            entry.meta.archs.join(" "),
        )) {
            rows.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape(
                    entry
                        .meta
                        .field("displayname")
                        .unwrap_or(&entry.meta.package)
                ),
                escape(&entry.meta.version),
                escape(&entry.meta.archs.join(" ")),
                if entry.beta { "β" } else { "" }
            ));
        }
    }
    let tr = |id: &str| escape(&i18n::tr_in(lang, id, &[]));
    let html = format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><meta name=\"robots\" content=\"noindex\"><title>{title}</title><style>{PAGE_STYLE}</style></head><body><h1>{title}</h1><p>{intro}</p><p><code>{address}</code></p><p>{steps}</p><h2>{packages}</h2><table><tr><th>{name}</th><th>{version}</th><th>{arch}</th><th></th></tr>{rows}</table></body></html>",
        title = tr("page-title"),
        intro = tr("page-intro"),
        steps = tr("page-steps"),
        packages = tr("page-packages"),
        name = tr("page-name"),
        version = tr("page-version"),
        arch = tr("page-arch"),
        address = escape(&address),
    );
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        html,
    )
        .into_response()
}

#[derive(serde::Deserialize)]
struct SignedQuery {
    e: u64,
    s: String,
}

#[derive(serde::Deserialize)]
struct IconQuery {
    /// Only in links of versions before 0.5.4.
    e: Option<u64>,
    s: String,
}

async fn download(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    headers: HeaderMap,
    Path((feed_id, asset, _name)): Path<(String, String, String)>,
    query: Result<Query<SignedQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let ip = client_ip(&state, peer, &headers);
    if state.downloads.check_key(&rate_key(ip)).is_err() {
        return too_many();
    }
    let Ok(Query(signed)) = query else {
        return not_found();
    };
    if !state
        .signer
        .verify(&["dl", &feed_id, &asset], signed.e, &signed.s)
    {
        return error(StatusCode::FORBIDDEN, t!("http-bad-signature"));
    }
    let Some(feed) = state.feeds.iter().find(|f| f.id == feed_id) else {
        return not_found();
    };
    if !allowed(feed, ip) {
        return not_found();
    }
    let catalog = state.indexer.catalog().await;
    let Some(entry) = catalog.get(&asset).cloned() else {
        return not_found();
    };
    if feed
        .sources
        .as_ref()
        .is_some_and(|s| !s.contains(&entry.source))
    {
        return not_found();
    }
    let source = &state.indexer.sources[entry.source];
    if source.download == DownloadMode::Redirect
        && let Some(url) = &entry.artifact.public_url
    {
        return Redirect::temporary(url).into_response();
    }
    let disposition = format!(
        "attachment; filename=\"{}\"",
        entry
            .artifact
            .file_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || "._-+".contains(*c))
            .collect::<String>()
    );
    let response_headers = |length: u64| {
        let mut builder = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CACHE_CONTROL, "private, max-age=3600")
            .header(header::CONTENT_LENGTH, length);
        if let Ok(value) = HeaderValue::from_str(&disposition) {
            builder = builder.header(header::CONTENT_DISPOSITION, value);
        }
        builder
    };
    if method == Method::HEAD {
        return response_headers(entry.size)
            .body(Body::empty())
            .unwrap_or_else(|_| not_found());
    }
    let Some(slot) = Slot::take(&state, ip) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, t!("http-busy"));
    };
    let stream: ByteStream = match &entry.artifact.fetch {
        Fetch::File(path) => match tokio::fs::File::open(path).await {
            Ok(file) => ReaderStream::new(file).boxed(),
            Err(_) => return not_found(),
        },
        Fetch::Http(url) => match source.open_http(url).await {
            Ok(response) => response
                .bytes_stream()
                .map_err(std::io::Error::other)
                .boxed(),
            Err(err) => {
                tracing::warn!("{}", t!("http-upstream-failed", error = err));
                return error(StatusCode::BAD_GATEWAY, t!("http-upstream"));
            }
        },
    };
    let body = verified(stream, Arc::clone(&entry), slot);
    tracing::info!(
        "{}",
        t!(
            "http-download",
            feed = feed.id,
            file = entry.artifact.file_name
        )
    );
    response_headers(entry.size)
        .body(body)
        .unwrap_or_else(|_| not_found())
}

type ByteStream = futures_util::stream::BoxStream<'static, std::io::Result<Bytes>>;

/// One running download. Counts against the total and against its client.
struct Slot {
    _permit: tokio::sync::OwnedSemaphorePermit,
    state: Arc<AppState>,
    client: IpAddr,
}

impl Slot {
    fn take(state: &Arc<AppState>, ip: IpAddr) -> Option<Self> {
        let permit = Arc::clone(&state.download_slots).try_acquire_owned().ok()?;
        let client = rate_key(ip);
        let mut active = state.active.lock().unwrap_or_else(PoisonError::into_inner);
        let count = active.entry(client).or_insert(0);
        if *count >= state.downloads_per_client {
            return None;
        }
        *count += 1;
        drop(active);
        Some(Self {
            _permit: permit,
            state: Arc::clone(state),
            client,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut active = self
            .state
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = active.get_mut(&self.client) {
            *count -= 1;
            if *count == 0 {
                active.remove(&self.client);
            }
        }
    }
}

/// Sends a package only if it is still the one that was checked. The last part
/// is held back until size and SHA-256 are known to match; otherwise the
/// transfer breaks off and the device discards it. A side that stalls for a
/// minute loses its place.
fn verified(mut stream: ByteStream, entry: Arc<Entry>, slot: Slot) -> Body {
    const STALL: Duration = Duration::from_secs(60);
    let (sender, receiver) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
    tokio::spawn(async move {
        let _slot = slot;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let mut held: Option<Bytes> = None;
        let intact = loop {
            match tokio::time::timeout(STALL, stream.next()).await {
                Ok(Some(Ok(chunk))) if !chunk.is_empty() => {
                    size += chunk.len() as u64;
                    if size > entry.size {
                        break false;
                    }
                    hasher.update(&chunk);
                    if let Some(ready) = held.replace(chunk)
                        && !matches!(
                            tokio::time::timeout(STALL, sender.send(Ok(ready))).await,
                            Ok(Ok(()))
                        )
                    {
                        // The device went away or stopped reading.
                        return;
                    }
                }
                Ok(Some(Ok(_))) => {}
                Ok(None) => {
                    break size == entry.size && hex::encode(hasher.finalize()) == entry.sha256;
                }
                Ok(Some(Err(_))) | Err(_) => break false,
            }
        };
        let last = if intact {
            held.map(Ok)
        } else {
            tracing::warn!("{}", t!("http-changed", file = entry.artifact.file_name));
            Some(Err(std::io::Error::other("package changed")))
        };
        if let Some(last) = last {
            let _ = tokio::time::timeout(STALL, sender.send(last)).await;
        }
    });
    Body::from_stream(futures_util::stream::unfold(
        receiver,
        |mut receiver| async { receiver.recv().await.map(|item| (item, receiver)) },
    ))
}

async fn icon(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((feed_id, file)): Path<(String, String)>,
    query: Result<Query<IconQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let ip = client_ip(&state, peer, &headers);
    if state.requests.check_key(&rate_key(ip)).is_err() {
        return too_many();
    }
    let Some(id) = file
        .strip_suffix(".png")
        .filter(|id| id.len() == 64 && id.chars().all(|c| c.is_ascii_hexdigit()))
    else {
        return not_found();
    };
    let Ok(Query(signed)) = query else {
        return not_found();
    };
    let Some(feed) = state.feeds.iter().find(|f| f.id == feed_id) else {
        return not_found();
    };
    let genuine = match signed.e {
        Some(expires) => state
            .signer
            .verify(&["icon", &feed_id, id], expires, &signed.s),
        None => state
            .signer
            .verify(&icon_parts(feed, id), sign::NEVER, &signed.s),
    };
    if !genuine {
        return error(StatusCode::FORBIDDEN, t!("http-bad-signature"));
    }
    if !allowed(feed, ip) {
        return not_found();
    }
    if !state.indexer.catalog().await.has_icon(id) {
        return not_found();
    }
    match state.indexer.store.icon(id) {
        Some(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "public, max-age=86400, immutable"),
            ],
            bytes,
        )
            .into_response(),
        None => not_found(),
    }
}

async fn webhook(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if state
        .requests
        .check_key(&rate_key(client_ip(&state, peer, &headers)))
        .is_err()
    {
        return too_many();
    }
    let Some(secret) = &state.webhook_secret else {
        return not_found();
    };
    let signature = [
        "x-forgejo-signature",
        "x-gitea-signature",
        "x-hub-signature-256",
    ]
    .iter()
    .find_map(|name| headers.get(*name))
    .and_then(|v| v.to_str().ok());
    match signature {
        Some(signature) if sign::verify_webhook(secret, &body, signature) => {
            state.indexer.trigger();
            StatusCode::NO_CONTENT.into_response()
        }
        _ => error(StatusCode::UNAUTHORIZED, t!("http-bad-signature")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_forwarded_addresses() {
        let ok = |text: &str| forwarded_address(text).map(|ip| ip.to_string());
        let v4 = IpAddr::from([192, 0, 2, 1]).to_string();
        assert_eq!(ok(&format!("{v4}:4711")), Some(v4.clone()));
        assert_eq!(ok("[2001:db8::1]:4711").as_deref(), Some("2001:db8::1"));
        assert_eq!(ok("[2001:db8::1]").as_deref(), Some("2001:db8::1"));
        assert_eq!(ok(&format!("::ffff:{v4}")), Some(v4));
        for bad in ["", "unknown", "_hidden", "2001:db8::1 x", "[]"] {
            assert_eq!(ok(bad), None, "{bad}");
        }
    }

    #[test]
    fn ipv6_rate_keys_cover_a_64() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:bbbb::2".parse().unwrap();
        assert_eq!(rate_key(a), rate_key(b));
        let v4 = IpAddr::from([192, 0, 2, 1]);
        assert_eq!(rate_key(v4), v4);
    }

    #[test]
    fn links_follow_the_way_the_request_came() {
        let urls: Vec<reqwest::Url> = [
            "https://packages.example.com",
            "http://nas.example.net:8095",
        ]
        .iter()
        .map(|u| u.parse().unwrap())
        .collect();
        let req = |host: &str, forwarded: bool| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, host.parse().unwrap());
            if forwarded {
                h.insert("x-forwarded-proto", "https".parse().unwrap());
            }
            link_base(&urls, false, &h, true)
        };
        // A host that is configured wins, either way.
        assert_eq!(
            req("nas.example.net:8095", false),
            "http://nas.example.net:8095"
        );
        assert_eq!(
            req("packages.example.com", true),
            "https://packages.example.com"
        );
        // Package Center on the NAS itself asks spkfeed directly.
        assert_eq!(req("127.0.0.1:8095", false), "http://127.0.0.1:8095");
        // A proxy that rewrote the host: the first public URL.
        assert_eq!(req("localhost:8095", true), "https://packages.example.com");
        // No usable host at all.
        assert_eq!(
            link_base(&urls, false, &HeaderMap::new(), false),
            "https://packages.example.com"
        );
        assert_eq!(
            link_base(&[], true, &HeaderMap::new(), false),
            "https://localhost"
        );
    }

    #[test]
    fn escapes_html() {
        assert_eq!(
            escape("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }
}
