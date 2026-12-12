//! Backends that hold SPK files: the Forgejo/Gitea generic package registry,
//! Forgejo/Gitea and GitHub release attachments, and a local directory.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::config::{self, ConfigError, DownloadMode, SourceConfig, SourceKind};
use crate::t;

const PAGE_SIZE: usize = 50;
const MAX_PAGES: usize = 200;
const MAX_API_BYTES: usize = 16 * 1024 * 1024;
const MAX_DIRECTORY_DEPTH: usize = 8;

/// One SPK file in a backend.
#[derive(Clone, Debug)]
pub struct Artifact {
    /// Stable identifier inside the source.
    pub id: String,
    /// Changes whenever the file content may have changed.
    pub revision: String,
    pub file_name: String,
    pub size: Option<u64>,
    pub prerelease: bool,
    pub fetch: Fetch,
    /// Where clients are sent in redirect mode.
    pub public_url: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Fetch {
    Http(String),
    File(PathBuf),
}

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("{0}")]
    Http(#[from] reqwest::Error),
    #[error("HTTP {status} from {url}")]
    Status { status: u16, url: String },
    #[error("response from {0} is too large")]
    TooLarge(String),
    #[error("invalid response from {url}: {message}")]
    Json { url: String, message: String },
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Config(#[from] ConfigError),
}

enum Backend {
    ForgejoPackages {
        base: String,
        owner: String,
        public: Option<String>,
    },
    ForgejoReleases {
        base: String,
        repos: Vec<String>,
        public: Option<String>,
        prereleases: bool,
    },
    Github {
        api: String,
        repos: Vec<String>,
        prereleases: bool,
    },
    Directory {
        path: PathBuf,
    },
}

#[derive(Deserialize)]
struct Repo {
    full_name: String,
    #[serde(default)]
    archived: bool,
    /// Forgejo states it. Repositories without releases are not asked.
    release_counter: Option<u64>,
}

/// Ways to list the repositories of an owner on Forgejo or Gitea.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Organization,
    User,
    Search,
}

pub struct Source {
    pub id: String,
    /// Identifies where the files come from. Part of every asset id, so data
    /// learned from one server is never used for another one.
    pub fingerprint: String,
    pub download: DownloadMode,
    pub beta: bool,
    pub include: BTreeSet<String>,
    pub exclude: BTreeSet<String>,
    pub exclude_versions: BTreeSet<String>,
    backend: Backend,
    api: reqwest::Client,
    files: reqwest::Client,
    routes: Mutex<HashMap<String, Route>>,
    /// Releases with SPK files left out only because they are pre-releases,
    /// as "owner/repo tag", from the last listing.
    skipped_prereleases: Mutex<BTreeSet<String>>,
}

pub fn user_agent() -> String {
    format!("spkfeed/{}", env!("CARGO_PKG_VERSION"))
}

/// The API never sends us elsewhere. Downloads may be redirected to a file
/// server, but never from HTTPS to HTTP. reqwest drops the token when the host
/// changes.
fn redirects(api: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        let Some(from) = attempt.previous().last().cloned() else {
            return attempt.follow();
        };
        let to = attempt.url();
        let downgrade = from.scheme() == "https" && to.scheme() != "https";
        let elsewhere = from.origin() != to.origin();
        if downgrade || (api && elsewhere) || attempt.previous().len() > 5 {
            attempt.error("redirect refused")
        } else {
            attempt.follow()
        }
    })
}

fn build_clients(
    token: Option<&str>,
    github: bool,
    ca_file: Option<&Path>,
) -> Result<(reqwest::Client, reqwest::Client), SourceError> {
    let mut headers = HeaderMap::new();
    if let Some(token) = token {
        let value = if github {
            format!("Bearer {token}")
        } else {
            format!("token {token}")
        };
        let mut value = HeaderValue::from_str(&value)
            .map_err(|_| ConfigError::Invalid(t!("config-bad-token")))?;
        value.set_sensitive(true);
        headers.insert(AUTHORIZATION, value);
    }
    if github {
        headers.insert(
            "X-GitHub-Api-Version",
            HeaderValue::from_static("2022-11-28"),
        );
    }
    let mut roots = Vec::new();
    if let Some(path) = ca_file {
        let pem = std::fs::read(path)?;
        roots = reqwest::Certificate::from_pem_bundle(&pem)?;
    }
    let builder = |timeout: Option<Duration>| {
        let mut builder = reqwest::Client::builder()
            .user_agent(user_agent())
            .default_headers(headers.clone())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(60))
            .redirect(redirects(timeout.is_some()))
            .tls_certs_merge(roots.clone());
        if let Some(timeout) = timeout {
            builder = builder.timeout(timeout);
        }
        builder.build()
    };
    Ok((builder(Some(Duration::from_secs(60)))?, builder(None)?))
}

impl Source {
    pub fn new(config: &SourceConfig) -> Result<Self, SourceError> {
        let read_token = |file: &Option<PathBuf>| -> Result<Option<String>, ConfigError> {
            file.as_deref().map(config::read_secret).transpose()
        };
        let trim = |url: &str| url.trim_end_matches('/').to_owned();
        let (backend, token, github, ca_file) = match &config.kind {
            SourceKind::ForgejoPackages {
                base_url,
                owner,
                public_url,
                token_file,
                ca_file,
            } => (
                Backend::ForgejoPackages {
                    base: trim(base_url),
                    owner: owner.clone(),
                    public: public_url.as_deref().map(trim),
                },
                read_token(token_file)?,
                false,
                ca_file.clone(),
            ),
            SourceKind::ForgejoReleases {
                base_url,
                repos,
                public_url,
                token_file,
                ca_file,
                prereleases,
            } => (
                Backend::ForgejoReleases {
                    base: trim(base_url),
                    repos: repos.clone(),
                    public: public_url.as_deref().map(trim),
                    prereleases: *prereleases,
                },
                read_token(token_file)?,
                false,
                ca_file.clone(),
            ),
            SourceKind::GithubReleases {
                api_url,
                repos,
                token_file,
                ca_file,
                prereleases,
            } => (
                Backend::Github {
                    api: trim(api_url),
                    repos: repos.clone(),
                    prereleases: *prereleases,
                },
                read_token(token_file)?,
                true,
                ca_file.clone(),
            ),
            SourceKind::Directory { path } => {
                (Backend::Directory { path: path.clone() }, None, false, None)
            }
        };
        let origin = match &backend {
            Backend::ForgejoPackages { base, owner, .. } => format!("packages {base} {owner}"),
            Backend::ForgejoReleases { base, .. } => format!("releases {base}"),
            Backend::Github { api, .. } => format!("github {api}"),
            Backend::Directory { path } => format!("directory {}", path.display()),
        };
        let (api, files) = build_clients(token.as_deref(), github, ca_file.as_deref())?;
        Ok(Self {
            id: config.id.clone(),
            fingerprint: format!("{} {origin}", config.id),
            download: config.download,
            beta: config.beta,
            include: config.include.clone(),
            exclude: config.exclude.clone(),
            exclude_versions: config.exclude_versions.clone(),
            backend,
            api,
            files,
            routes: Mutex::default(),
            skipped_prereleases: Mutex::default(),
        })
    }

    /// Releases with SPK files that the last listing left out because they
    /// are pre-releases and the source does not take them.
    pub fn skipped_prereleases(&self) -> Vec<String> {
        self.skipped_prereleases
            .lock()
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Takes over what the same source knew before a reload.
    pub fn inherit(&self, old: &Self) {
        self.note_skipped(old.skipped_prereleases().into_iter().collect());
    }

    fn note_skipped(&self, found: BTreeSet<String>) {
        if let Ok(mut set) = self.skipped_prereleases.lock() {
            *set = found;
        }
    }

    /// The folder of a directory source.
    pub fn directory(&self) -> Option<&Path> {
        match &self.backend {
            Backend::Directory { path } => Some(path),
            _ => None,
        }
    }

    /// Whether a package version passes the include and exclude lists.
    pub fn wants(&self, package: &str, version: &str) -> bool {
        (self.include.is_empty() || self.include.contains(package))
            && !self.exclude.contains(package)
            && !self
                .exclude_versions
                .iter()
                .any(|entry| version_matches(entry, package, version))
    }

    pub async fn list(&self) -> Result<Vec<Artifact>, SourceError> {
        match &self.backend {
            Backend::ForgejoPackages {
                base,
                owner,
                public,
            } => {
                self.list_forgejo_packages(base, owner, public.as_deref())
                    .await
            }
            Backend::ForgejoReleases {
                base,
                repos,
                public,
                prereleases,
            } => {
                self.list_forgejo_releases(base, repos, public.as_deref(), *prereleases)
                    .await
            }
            Backend::Github {
                api,
                repos,
                prereleases,
            } => self.list_github(api, repos, *prereleases).await,
            Backend::Directory { path } => {
                let path = path.clone();
                tokio::task::spawn_blocking(move || list_directory(&path))
                    .await
                    .map_err(std::io::Error::other)?
            }
        }
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        github: bool,
    ) -> Result<T, SourceError> {
        self.get_page(url, github).await.map(|(value, _)| value)
    }

    /// One response, and what its headers say about further pages.
    async fn get_page<T: DeserializeOwned>(
        &self,
        url: &str,
        github: bool,
    ) -> Result<(T, HeaderMap), SourceError> {
        let mut request = self.api.get(url);
        request = request.header(
            ACCEPT,
            if github {
                "application/vnd.github+json"
            } else {
                "application/json"
            },
        );
        let mut response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            return Err(SourceError::Status {
                status: status.as_u16(),
                url: redact(url),
            });
        }
        let headers = response.headers().clone();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > MAX_API_BYTES {
                return Err(SourceError::TooLarge(redact(url)));
            }
            body.extend_from_slice(&chunk);
        }
        let value = serde_json::from_slice(&body).map_err(|e| SourceError::Json {
            url: redact(url),
            message: e.to_string(),
        })?;
        Ok((value, headers))
    }

    /// Fetches every page of a paginated list endpoint.
    async fn get_pages<T: DeserializeOwned>(
        &self,
        url: &str,
        github: bool,
    ) -> Result<Vec<T>, SourceError> {
        self.get_pages_of(url, github, |page: Vec<T>| page).await
    }

    async fn get_pages_of<P: DeserializeOwned, T>(
        &self,
        url: &str,
        github: bool,
        items: impl Fn(P) -> Vec<T>,
    ) -> Result<Vec<T>, SourceError> {
        let mut all = Vec::new();
        let separator = if url.contains('?') { '&' } else { '?' };
        let size_param = if github { "per_page" } else { "limit" };
        for page in 1..=MAX_PAGES {
            let page_url = format!("{url}{separator}page={page}&{size_param}={PAGE_SIZE}");
            let (content, headers) = self.get_page(&page_url, github).await?;
            let list = items(content);
            let count = list.len();
            all.extend(list);
            if count == 0 || !more_pages(&headers, count, all.len()) {
                return Ok(all);
            }
        }
        // An incomplete list would make packages disappear.
        Err(SourceError::TooLarge(redact(url)))
    }

    async fn list_forgejo_packages(
        &self,
        base: &str,
        owner: &str,
        public: Option<&str>,
    ) -> Result<Vec<Artifact>, SourceError> {
        #[derive(Deserialize)]
        struct Package {
            name: String,
            version: String,
        }
        #[derive(Deserialize)]
        struct PackageFile {
            name: String,
            #[serde(alias = "Size")]
            size: Option<u64>,
            sha256: Option<String>,
        }
        let owner_enc = encode(owner);
        let packages: Vec<Package> = self
            .get_pages(
                &format!("{base}/api/v1/packages/{owner_enc}?type=generic"),
                false,
            )
            .await?;
        let mut artifacts = Vec::new();
        for package in packages {
            let (name, version) = (encode(&package.name), encode(&package.version));
            let files: Vec<PackageFile> = self
                .get_json(
                    &format!("{base}/api/v1/packages/{owner_enc}/generic/{name}/{version}/files"),
                    false,
                )
                .await?;
            for file in files.into_iter().filter(|f| is_spk(&f.name)) {
                let path = format!(
                    "/api/packages/{owner_enc}/generic/{name}/{version}/{}",
                    encode(&file.name)
                );
                artifacts.push(Artifact {
                    id: format!("{}/{}/{}", package.name, package.version, file.name),
                    revision: file
                        .sha256
                        .clone()
                        .unwrap_or_else(|| format!("size:{}", file.size.unwrap_or(0))),
                    file_name: file.name,
                    size: file.size,
                    prerelease: false,
                    fetch: Fetch::Http(format!("{base}{path}")),
                    public_url: public.map(|p| format!("{p}{path}")),
                });
            }
        }
        Ok(artifacts)
    }

    /// `owner/name` as it is, `owner/*` as all repositories of the owner.
    async fn expand_repos(
        &self,
        base: &str,
        repos: &[String],
        github: bool,
    ) -> Result<Vec<String>, SourceError> {
        let mut out = BTreeSet::new();
        for repo in repos {
            match repo.split_once('/') {
                Some((owner, "*")) => {
                    let listed = if github {
                        self.github_repos(base, owner).await?
                    } else {
                        self.forgejo_repos(base, owner).await?
                    };
                    out.extend(
                        listed
                            .into_iter()
                            .filter(|r| !r.archived && r.release_counter != Some(0))
                            .map(|r| r.full_name),
                    );
                }
                Some(_) => {
                    out.insert(repo.clone());
                }
                None => {
                    return Err(ConfigError::Invalid(t!("config-bad-repo", repo = repo)).into());
                }
            }
        }
        Ok(out.into_iter().collect())
    }

    async fn github_repos(&self, api: &str, owner: &str) -> Result<Vec<Repo>, SourceError> {
        let owner = encode(owner);
        match self
            .get_pages(&format!("{api}/orgs/{owner}/repos?type=public"), true)
            .await
        {
            Err(SourceError::Status { status: 404, .. }) => {
                self.get_pages(&format!("{api}/users/{owner}/repos"), true)
                    .await
            }
            other => other,
        }
    }

    /// Listing an organization or a user needs rights of its own. The search
    /// gets by with `read:repository`, but lists the repositories of everyone,
    /// so it comes last. What worked is remembered.
    async fn forgejo_repos(&self, base: &str, owner: &str) -> Result<Vec<Repo>, SourceError> {
        let known = self.routes().get(owner).copied();
        if let Some(route) = known {
            match self.forgejo_repos_by(route, base, owner).await {
                // The rights of the token or the owner changed: start over.
                Err(SourceError::Status {
                    status: 403 | 404, ..
                }) => {
                    self.routes().remove(owner);
                }
                other => return other,
            }
        }
        let mut forbidden = false;
        let mut last = None;
        for route in [Route::Organization, Route::User, Route::Search] {
            // Both do not know the owner, and both were allowed to look.
            if route == Route::Search && !forbidden {
                break;
            }
            match self.forgejo_repos_by(route, base, owner).await {
                Err(error @ SourceError::Status { status: 403, .. }) => {
                    forbidden = true;
                    last = Some(error);
                }
                Err(error @ SourceError::Status { status: 404, .. }) => last = Some(error),
                Ok(list) => {
                    self.routes().insert(owner.to_owned(), route);
                    return Ok(list);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last.expect("at least one route was tried"))
    }

    fn routes(&self) -> std::sync::MutexGuard<'_, HashMap<String, Route>> {
        self.routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn forgejo_repos_by(
        &self,
        route: Route,
        base: &str,
        owner: &str,
    ) -> Result<Vec<Repo>, SourceError> {
        #[derive(Deserialize)]
        struct Found {
            data: Vec<Repo>,
        }
        let name = encode(owner);
        match route {
            Route::Organization => {
                self.get_pages(&format!("{base}/api/v1/orgs/{name}/repos"), false)
                    .await
            }
            Route::User => {
                self.get_pages(&format!("{base}/api/v1/users/{name}/repos"), false)
                    .await
            }
            Route::Search => {
                let url = format!("{base}/api/v1/repos/search?archived=false&sort=alpha&order=asc");
                let mut list = self
                    .get_pages_of(&url, false, |found: Found| found.data)
                    .await?;
                list.retain(|r| {
                    r.full_name
                        .split_once('/')
                        .is_some_and(|(o, _)| o.eq_ignore_ascii_case(owner))
                });
                Ok(list)
            }
        }
    }

    async fn list_forgejo_releases(
        &self,
        base: &str,
        repos: &[String],
        public: Option<&str>,
        prereleases: bool,
    ) -> Result<Vec<Artifact>, SourceError> {
        #[derive(Deserialize)]
        struct Asset {
            id: u64,
            name: String,
            size: Option<u64>,
            uuid: Option<String>,
            browser_download_url: Option<String>,
        }
        #[derive(Deserialize)]
        struct Release {
            tag_name: String,
            #[serde(default)]
            draft: bool,
            #[serde(default)]
            prerelease: bool,
            #[serde(default)]
            assets: Vec<Asset>,
        }
        let repos = self.expand_repos(base, repos, false).await?;
        let mut artifacts = Vec::new();
        let mut skipped = BTreeSet::new();
        for full in repos {
            let path = full.split('/').map(encode).collect::<Vec<_>>().join("/");
            let releases: Vec<Release> = self
                .get_pages(&format!("{base}/api/v1/repos/{path}/releases"), false)
                .await?;
            for release in releases {
                if release.draft {
                    continue;
                }
                if release.prerelease && !prereleases {
                    if release.assets.iter().any(|a| is_spk(&a.name)) {
                        skipped.insert(format!("{full} {}", release.tag_name));
                    }
                    continue;
                }
                for asset in release.assets.into_iter().filter(|a| is_spk(&a.name)) {
                    let fetch = match (&asset.uuid, &asset.browser_download_url) {
                        (Some(uuid), _) => format!("{base}/attachments/{}", encode(uuid)),
                        (None, Some(url)) => rebase(url, public, base),
                        (None, None) => continue,
                    };
                    let public_url = public.map(|_| {
                        asset
                            .browser_download_url
                            .clone()
                            .unwrap_or_else(|| fetch.clone())
                    });
                    artifacts.push(Artifact {
                        id: format!("{full}/{}/{}", release.tag_name, asset.name),
                        revision: format!("{}:{}", asset.id, asset.size.unwrap_or(0)),
                        file_name: asset.name,
                        size: asset.size,
                        prerelease: release.prerelease,
                        fetch: Fetch::Http(fetch),
                        public_url,
                    });
                }
            }
        }
        self.note_skipped(skipped);
        Ok(artifacts)
    }

    async fn list_github(
        &self,
        api: &str,
        repos: &[String],
        prereleases: bool,
    ) -> Result<Vec<Artifact>, SourceError> {
        #[derive(Deserialize)]
        struct Asset {
            id: u64,
            name: String,
            size: Option<u64>,
            url: String,
            browser_download_url: Option<String>,
            updated_at: Option<String>,
        }
        #[derive(Deserialize)]
        struct Release {
            tag_name: String,
            #[serde(default)]
            draft: bool,
            #[serde(default)]
            prerelease: bool,
            #[serde(default)]
            assets: Vec<Asset>,
        }
        let repos = self.expand_repos(api, repos, true).await?;
        let mut artifacts = Vec::new();
        let mut skipped = BTreeSet::new();
        for full in repos {
            let path = full.split('/').map(encode).collect::<Vec<_>>().join("/");
            let releases: Vec<Release> = self
                .get_pages(&format!("{api}/repos/{path}/releases"), true)
                .await?;
            for release in releases {
                if release.draft {
                    continue;
                }
                if release.prerelease && !prereleases {
                    if release.assets.iter().any(|a| is_spk(&a.name)) {
                        skipped.insert(format!("{full} {}", release.tag_name));
                    }
                    continue;
                }
                for asset in release.assets.into_iter().filter(|a| is_spk(&a.name)) {
                    artifacts.push(Artifact {
                        id: format!("{full}/{}/{}", release.tag_name, asset.name),
                        revision: format!(
                            "{}:{}:{}",
                            asset.id,
                            asset.size.unwrap_or(0),
                            asset.updated_at.unwrap_or_default()
                        ),
                        file_name: asset.name,
                        size: asset.size,
                        prerelease: release.prerelease,
                        fetch: Fetch::Http(asset.url),
                        public_url: asset.browser_download_url,
                    });
                }
            }
        }
        self.note_skipped(skipped);
        Ok(artifacts)
    }

    /// Starts a download of the artifact. GitHub asset API URLs need an octet-stream Accept header.
    pub async fn open_http(&self, url: &str) -> Result<reqwest::Response, SourceError> {
        let response = self
            .files
            .get(url)
            .header(ACCEPT, "application/octet-stream")
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(SourceError::Status {
                status: status.as_u16(),
                url: redact(url),
            });
        }
        Ok(response)
    }
}

/// Recycle bins (`#recycle`), metadata of the NAS (`@eaDir`) and hidden files,
/// among them uploads that are still running.
pub fn hidden(name: &str) -> bool {
    name.starts_with(['#', '@', '.'])
}

pub fn is_spk(name: &str) -> bool {
    name.len() > 4 && name.to_ascii_lowercase().ends_with(".spk")
}

/// Servers may send smaller pages than asked for, so a short page does not
/// mean that it is the last one.
fn more_pages(headers: &HeaderMap, count: usize, so_far: usize) -> bool {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(link) = text("link") {
        return link.contains("rel=\"next\"");
    }
    if let Some(total) = text("x-total-count").and_then(|t| t.parse::<usize>().ok()) {
        return so_far < total;
    }
    count >= PAGE_SIZE
}

/// Percent-encodes one URL path segment.
pub fn encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Replaces the public origin of a Forgejo URL with the internal base URL.
fn rebase(url: &str, public: Option<&str>, base: &str) -> String {
    match public.and_then(|p| url.strip_prefix(p)) {
        Some(rest) => format!("{base}{rest}"),
        None => url.to_owned(),
    }
}

/// Drops the query string, so tokens never end up in logs.
pub fn redact(url: &str) -> String {
    match url.split_once('?') {
        Some((head, _)) => format!("{head}?…"),
        None => url.to_owned(),
    }
}

fn rights(meta: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        u32::from(meta.permissions().readonly())
    }
}

fn list_directory(root: &Path) -> Result<Vec<Artifact>, SourceError> {
    let mut artifacts = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if hidden(&entry.file_name().to_string_lossy()) {
                continue;
            }
            let meta = std::fs::symlink_metadata(entry.path())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                if depth < MAX_DIRECTORY_DEPTH {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !meta.is_file() || !is_spk(&name) {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            let modified = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            artifacts.push(Artifact {
                id: relative,
                // With the rights: an unreadable package that becomes readable is
                // looked at again at once.
                revision: format!("{}:{modified}:{:o}", meta.len(), rights(&meta)),
                file_name: name,
                size: Some(meta.len()),
                prerelease: false,
                fetch: Fetch::File(path),
                public_url: None,
            });
        }
    }
    artifacts.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(artifacts)
}

/// `package=version` matches the version exactly or its part before the build
/// number: `AdvancedACME=0.1.91` also matches `0.1.91-0001`. A `*` at the end
/// stands for at least one more digit or letter of the same part:
/// `AdvancedACME=0.1.9*` leaves out 0.1.90, 0.1.91, 0.1.900 and so on, but not
/// 0.1.9 itself and not 0.1.9.b.
fn version_matches(entry: &str, package: &str, version: &str) -> bool {
    let upstream = version.split_once('-').map_or(version, |(up, _)| up);
    entry.split_once('=').is_some_and(|(p, v)| {
        p == package
            && match v.strip_suffix('*') {
                Some(prefix) => upstream.strip_prefix(prefix).is_some_and(|rest| {
                    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric())
                }),
                None => v == version || v == upstream,
            }
    })
}

/// Whether an entry of `exclude_versions` is written as `package=version`,
/// with at most one `*`, at the end, after at least one character.
pub fn valid_version_entry(entry: &str) -> bool {
    let Some((package, version)) = entry.split_once('=') else {
        return false;
    };
    let plain = version.strip_suffix('*').unwrap_or(version);
    !package.is_empty()
        && !plain.is_empty()
        && package
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && plain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.+~".contains(c))
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_star_leaves_out_a_series() {
        let series = "AdvancedACME=0.1.9*";
        for hit in ["0.1.90", "0.1.90-0001", "0.1.91", "0.1.95-0003", "0.1.900"] {
            assert!(version_matches(series, "AdvancedACME", hit), "{hit}");
        }
        for miss in [
            "0.1.9",
            "0.1.9-0001",
            "0.1.9.b",
            "0.1.18-0001",
            "0.1.8",
            "0.2.9",
        ] {
            assert!(!version_matches(series, "AdvancedACME", miss), "{miss}");
        }
        assert!(!version_matches(series, "DarkMode", "0.1.91"));
        for good in [
            "AdvancedACME=0.1.91",
            "AdvancedACME=0.1.91-0001",
            "AdvancedACME=0.1.9*",
            "a-b_c=1.0+x~2",
        ] {
            assert!(valid_version_entry(good), "{good}");
        }
        for bad in [
            "0.1.91",
            "=0.1.91",
            "AdvancedACME=",
            "AdvancedACME=*",
            "AdvancedACME=0.1.*9",
            "AdvancedACME=0.1.9**",
            "AdvancedACME=0.1.9 ",
            "Advanced ACME=0.1.9",
            "AdvancedACME=0.1.9?",
        ] {
            assert!(!valid_version_entry(bad), "{bad}");
        }
    }

    #[test]
    fn single_versions_can_be_left_out() {
        let entry = "AdvancedACME=0.1.91";
        assert!(version_matches(entry, "AdvancedACME", "0.1.91"));
        assert!(
            version_matches(entry, "AdvancedACME", "0.1.91-0001"),
            "build number"
        );
        assert!(!version_matches(entry, "AdvancedACME", "0.1.9"));
        assert!(!version_matches(entry, "AdvancedACME", "0.1.911-0001"));
        assert!(!version_matches(entry, "AdvancedACME", "0.1.91a"));
        assert!(
            !version_matches(entry, "DarkMode", "0.1.91"),
            "other package"
        );
        assert!(
            !version_matches("AdvancedACME", "AdvancedACME", "0.1.91"),
            "no version"
        );
    }
    use super::*;

    #[test]
    fn encodes_path_segments() {
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
        assert_eq!(encode("pkg_1.0-1.spk"), "pkg_1.0-1.spk");
    }

    #[test]
    fn redacts_queries() {
        assert_eq!(redact("https://x/y?token=secret"), "https://x/y?…");
    }

    #[test]
    fn rebases_public_urls() {
        assert_eq!(
            rebase(
                "https://git.example.com/o/r/releases/download/v1/a.spk",
                Some("https://git.example.com"),
                "http://git.example.net:3000"
            ),
            "http://git.example.net:3000/o/r/releases/download/v1/a.spk"
        );
    }

    #[test]
    fn deleted_and_hidden_packages_are_not_listed() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["#recycle", "@eaDir", "@tmp", ".git", "ok"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            std::fs::write(dir.path().join(folder).join("a.spk"), b"x").unwrap();
        }
        std::fs::write(dir.path().join(".upload.spk"), b"x").unwrap();
        let list = list_directory(dir.path()).unwrap();
        let ids: Vec<_> = list.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["ok/a.spk"]);
    }

    #[test]
    fn lists_directory_without_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/a.spk"), b"x").unwrap();
        std::fs::write(dir.path().join("b.txt"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", dir.path().join("evil.spk")).unwrap();
        let list = list_directory(dir.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "sub/a.spk");
    }
}
