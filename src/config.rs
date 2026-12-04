//! Configuration file (TOML). Secrets are never written inline: every secret is
//! read from a file, which fits Docker secrets and systemd credentials.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;

use ipnet::IpNet;
use serde::Deserialize;

use crate::t;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: Server,
    #[serde(default)]
    pub cache: Cache,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub webhook: Option<Webhook>,
    #[serde(default, rename = "source")]
    pub sources: Vec<SourceConfig>,
    #[serde(default, rename = "feed")]
    pub feeds: Vec<FeedConfig>,
    /// Language of log messages (`en`, `de`). Defaults to the environment.
    pub language: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// Base URLs under which clients reach spkfeed, for example
    /// `https://packages.example.com`. Links in the feed use the entry whose
    /// host matches the request; the first entry is the default.
    #[serde(default)]
    pub public_urls: Vec<String>,
    /// Reverse proxies whose `X-Forwarded-For`/`X-Forwarded-Proto` headers are trusted.
    #[serde(default)]
    pub trusted_proxies: Vec<IpNet>,
    #[serde(default)]
    pub tls: Option<Tls>,
    /// File with the key for signed links (at least 64 hex characters). Without
    /// it a key is created in the cache folder, or for this run only.
    pub signing_key_file: Option<PathBuf>,
    /// Sends `Strict-Transport-Security`. On by default when `tls` is set.
    pub hsts: Option<bool>,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            public_urls: Vec::new(),
            trusted_proxies: Vec::new(),
            tls: None,
            signing_key_file: None,
            hsts: None,
        }
    }
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], 8080))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    #[serde(default = "default_cache_dir")]
    pub dir: PathBuf,
    /// `false` keeps everything in memory. Nothing is written to disk then.
    #[serde(default = "default_true")]
    pub persist: bool,
    /// Reads the sources regularly. Off by default: webhooks and `max_age` do
    /// not cause any work while nothing happens.
    #[serde(default, with = "optional_duration")]
    pub refresh_interval: Option<Duration>,
    /// A device that asks gets the sources read first if the index is older.
    #[serde(default = "default_max_age", with = "optional_duration")]
    pub max_age: Option<Duration>,
    /// Extra looks after a webhook, because release files are often attached
    /// after the release was announced.
    #[serde(default = "default_recheck", with = "durations")]
    pub recheck: Vec<Duration>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            dir: default_cache_dir(),
            persist: true,
            refresh_interval: None,
            max_age: default_max_age(),
            recheck: default_recheck(),
        }
    }
}

pub fn default_cache_dir() -> PathBuf {
    PathBuf::from("/var/cache/spkfeed")
}

fn default_true() -> bool {
    true
}

fn default_max_age() -> Option<Duration> {
    Some(Duration::from_secs(3600))
}

fn default_recheck() -> Vec<Duration> {
    vec![Duration::from_secs(120), Duration::from_secs(600)]
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Largest SPK that is indexed or passed through, in bytes.
    #[serde(default = "default_max_spk")]
    pub max_spk_bytes: u64,
    /// Feed and icon requests per client address and minute.
    #[serde(default = "default_requests_per_minute")]
    pub requests_per_minute: u32,
    /// Downloads per client address and minute.
    #[serde(default = "default_downloads_per_minute")]
    pub downloads_per_minute: u32,
    /// Downloads one client address may have at the same time.
    #[serde(default = "default_downloads_per_client")]
    pub downloads_per_client: usize,
    /// Downloads served at the same time.
    #[serde(default = "default_concurrent_downloads")]
    pub concurrent_downloads: usize,
    /// How long signed download and icon links stay valid.
    #[serde(default = "default_link_ttl", with = "duration_serde")]
    pub link_ttl: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_spk_bytes: default_max_spk(),
            requests_per_minute: default_requests_per_minute(),
            downloads_per_minute: default_downloads_per_minute(),
            downloads_per_client: default_downloads_per_client(),
            concurrent_downloads: default_concurrent_downloads(),
            link_ttl: default_link_ttl(),
        }
    }
}

fn default_max_spk() -> u64 {
    2 * 1024 * 1024 * 1024
}
fn default_requests_per_minute() -> u32 {
    120
}
fn default_downloads_per_minute() -> u32 {
    20
}
fn default_downloads_per_client() -> usize {
    4
}
fn default_concurrent_downloads() -> usize {
    16
}
fn default_link_ttl() -> Duration {
    Duration::from_secs(7 * 24 * 3600)
}

/// Push notifications from Forgejo, Gitea or GitHub that trigger a refresh.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Webhook {
    #[serde(default = "default_webhook_path")]
    pub path: String,
    /// File holding the shared secret used to sign webhook payloads.
    pub secret_file: PathBuf,
}

fn default_webhook_path() -> String {
    "/hooks/refresh".to_owned()
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadMode {
    /// spkfeed streams the file; the backend stays hidden and may be private.
    #[default]
    Proxy,
    /// Clients are redirected to the backend's public download URL.
    Redirect,
}

// `deny_unknown_fields` does not work together with `flatten`;
// `check_source_keys` catches typos in [[source]] tables instead.
#[derive(Clone, Debug, Deserialize)]
pub struct SourceConfig {
    pub id: String,
    #[serde(flatten)]
    pub kind: SourceKind,
    #[serde(default)]
    pub download: DownloadMode,
    /// Treat every package of this source as beta.
    #[serde(default)]
    pub beta: bool,
    /// Only these package names (INFO `package`) are used. Empty means all.
    #[serde(default)]
    pub include: BTreeSet<String>,
    #[serde(default)]
    pub exclude: BTreeSet<String>,
    /// Single versions that are never offered, as `package=version`, for
    /// example a test build whose number is higher than the next release.
    #[serde(default)]
    pub exclude_versions: BTreeSet<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SourceKind {
    /// Generic package registry of a Forgejo or Gitea user or organization.
    #[serde(alias = "gitea-packages")]
    ForgejoPackages {
        base_url: String,
        owner: String,
        /// Public base URL of the same instance, needed for `download = "redirect"`.
        public_url: Option<String>,
        token_file: Option<PathBuf>,
        ca_file: Option<PathBuf>,
    },
    /// Release attachments of Forgejo or Gitea repositories (`owner/repo` or `owner/*`).
    #[serde(alias = "gitea-releases")]
    ForgejoReleases {
        base_url: String,
        repos: Vec<String>,
        public_url: Option<String>,
        token_file: Option<PathBuf>,
        ca_file: Option<PathBuf>,
        #[serde(default)]
        prereleases: bool,
    },
    /// Release assets of GitHub repositories (`owner/repo` or `owner/*`).
    GithubReleases {
        #[serde(default = "default_github_api")]
        api_url: String,
        repos: Vec<String>,
        token_file: Option<PathBuf>,
        ca_file: Option<PathBuf>,
        #[serde(default)]
        prereleases: bool,
    },
    /// A local directory with `.spk` files (searched recursively, symlinks are skipped).
    Directory { path: PathBuf },
}

fn default_github_api() -> String {
    "https://api.github.com".to_owned()
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BetaPolicy {
    /// Beta versions only for devices that enabled beta updates in Package Center.
    #[default]
    Channel,
    Always,
    Never,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedConfig {
    pub id: String,
    /// Path of the feed, for example `/` or `/synology`.
    #[serde(default = "default_feed_path")]
    pub path: String,
    /// Sources this feed offers. Empty means all sources.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Optional secret path segment: the package source URL becomes `<path>/<secret>`.
    /// Package Center cannot send credentials, so this is how a feed is kept private.
    pub secret_file: Option<PathBuf>,
    /// Client networks allowed to use the feed. Empty means everyone.
    #[serde(default)]
    pub allow_from: Vec<IpNet>,
    #[serde(default)]
    pub beta: BetaPolicy,
}

fn default_feed_path() -> String {
    "/".to_owned()
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0}")]
    Invalid(String),
    #[error("{path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    Parse(#[from] toml::de::Error),
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text)?;
        check_source_keys(&toml::from_str(text)?)?;
        config.validate()?;
        Ok(config)
    }

    /// Tokens and certificates of the sources.
    pub fn source_files(&self) -> BTreeSet<PathBuf> {
        let mut files = BTreeSet::new();
        for source in &self.sources {
            match &source.kind {
                SourceKind::ForgejoPackages {
                    token_file,
                    ca_file,
                    ..
                }
                | SourceKind::ForgejoReleases {
                    token_file,
                    ca_file,
                    ..
                }
                | SourceKind::GithubReleases {
                    token_file,
                    ca_file,
                    ..
                } => {
                    files.extend(token_file.iter().chain(ca_file).cloned());
                }
                SourceKind::Directory { .. } => {}
            }
        }
        files
    }

    /// Every file whose content matters: changes to them are applied live.
    pub fn files(&self) -> BTreeSet<PathBuf> {
        let mut files = self.source_files();
        files.extend(self.feeds.iter().filter_map(|f| f.secret_file.clone()));
        files.extend(self.webhook.iter().map(|w| w.secret_file.clone()));
        if let Some(tls) = &self.server.tls {
            files.extend([tls.cert_file.clone(), tls.key_file.clone()]);
        }
        files
    }

    /// Settings that work but weaken the protection. Shown by `spkfeed check`.
    pub fn advice(&self) -> Vec<String> {
        let mut advice = Vec::new();
        for source in &self.sources {
            let (url, token) = match &source.kind {
                SourceKind::ForgejoPackages {
                    base_url,
                    token_file,
                    ..
                }
                | SourceKind::ForgejoReleases {
                    base_url,
                    token_file,
                    ..
                } => (base_url, token_file),
                SourceKind::GithubReleases {
                    api_url,
                    token_file,
                    ..
                } => (api_url, token_file),
                SourceKind::Directory { .. } => continue,
            };
            if token.is_some() && url.starts_with("http://") {
                advice.push(t!("advice-plain-token", id = source.id));
            }
            if source.download == DownloadMode::Redirect {
                advice.push(t!("advice-redirect", id = source.id));
            }
        }
        if self
            .feeds
            .iter()
            .all(|f| f.secret_file.is_none() && f.allow_from.is_empty())
        {
            advice.push(t!("advice-public"));
        }
        if self
            .server
            .trusted_proxies
            .iter()
            .any(|p| p.prefix_len() < 8)
        {
            advice.push(t!("advice-wide-proxy"));
        }
        #[cfg(unix)]
        for file in self.files() {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).map_or(0, |m| m.permissions().mode());
            if mode & 0o022 != 0 {
                advice.push(t!("advice-writable", path = file.display()));
            }
        }
        advice
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |message: String| Err(ConfigError::Invalid(message));
        if self.sources.is_empty() {
            return invalid(t!("config-no-sources"));
        }
        let mut ids = BTreeSet::new();
        for source in &self.sources {
            if !valid_id(&source.id) || !ids.insert(source.id.as_str()) {
                return invalid(t!("config-bad-source-id", id = source.id));
            }
            if source.download == DownloadMode::Redirect {
                let has_public = match &source.kind {
                    SourceKind::ForgejoPackages { public_url, .. }
                    | SourceKind::ForgejoReleases { public_url, .. } => public_url.is_some(),
                    SourceKind::GithubReleases { .. } => true,
                    SourceKind::Directory { .. } => false,
                };
                if !has_public {
                    return invalid(t!("config-redirect-needs-public-url", id = source.id));
                }
            }
            for url in source_urls(&source.kind) {
                check_url(url)?;
            }
            for entry in &source.exclude_versions {
                if !crate::source::valid_version_entry(entry) {
                    return invalid(t!("config-bad-exclude-version", entry = entry));
                }
            }
        }
        if self.feeds.is_empty() {
            return invalid(t!("config-no-feeds"));
        }
        let mut feed_ids = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for feed in &self.feeds {
            if !valid_id(&feed.id) || !feed_ids.insert(feed.id.as_str()) {
                return invalid(t!("config-bad-feed-id", id = feed.id));
            }
            if !valid_path(&feed.path) || !paths.insert(normalize_path(&feed.path)) {
                return invalid(t!("config-bad-feed-path", path = feed.path));
            }
            // Without a forwarded address every client has the address of the
            // proxy. It must not be among the allowed ones.
            let proxies = &self.server.trusted_proxies;
            if feed.allow_from.iter().any(|a| {
                proxies
                    .iter()
                    .any(|p| a.contains(&p.network()) || p.contains(&a.network()))
            }) {
                return invalid(t!("config-allow-proxy", feed = feed.id));
            }
            for source in &feed.sources {
                if !ids.contains(source.as_str()) {
                    return invalid(t!("config-unknown-source", feed = feed.id, source = source));
                }
            }
        }
        for url in &self.server.public_urls {
            check_url(url)?;
        }
        if let Some(webhook) = &self.webhook
            && !valid_path(&webhook.path)
        {
            return invalid(t!("config-bad-feed-path", path = webhook.path));
        }
        Ok(())
    }
}

/// Rejects unknown keys in [[source]] tables, so typos do not go unnoticed.
fn check_source_keys(document: &toml::Table) -> Result<(), ConfigError> {
    const COMMON: &[&str] = &[
        "id",
        "kind",
        "download",
        "beta",
        "include",
        "exclude",
        "exclude_versions",
    ];
    let Some(sources) = document.get("source").and_then(toml::Value::as_array) else {
        return Ok(());
    };
    for source in sources.iter().filter_map(toml::Value::as_table) {
        let kind = source
            .get("kind")
            .and_then(toml::Value::as_str)
            .unwrap_or_default();
        let specific: &[&str] = match kind {
            "forgejo-packages" | "gitea-packages" => {
                &["base_url", "owner", "public_url", "token_file", "ca_file"]
            }
            "forgejo-releases" | "gitea-releases" => &[
                "base_url",
                "repos",
                "public_url",
                "token_file",
                "ca_file",
                "prereleases",
            ],
            "github-releases" => &["api_url", "repos", "token_file", "ca_file", "prereleases"],
            "directory" => &["path"],
            _ => &[],
        };
        if let Some(key) = source
            .keys()
            .find(|k| !COMMON.contains(&k.as_str()) && !specific.contains(&k.as_str()))
        {
            return Err(ConfigError::Invalid(t!(
                "config-unknown-key",
                key = key,
                kind = kind
            )));
        }
    }
    Ok(())
}

fn source_urls(kind: &SourceKind) -> Vec<&str> {
    match kind {
        SourceKind::ForgejoPackages {
            base_url,
            public_url,
            ..
        }
        | SourceKind::ForgejoReleases {
            base_url,
            public_url,
            ..
        } => std::iter::once(base_url.as_str())
            .chain(public_url.as_deref())
            .collect(),
        SourceKind::GithubReleases { api_url, .. } => vec![api_url.as_str()],
        SourceKind::Directory { .. } => Vec::new(),
    }
}

fn check_url(url: &str) -> Result<(), ConfigError> {
    match reqwest::Url::parse(url) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some() => {
            Ok(())
        }
        _ => Err(ConfigError::Invalid(t!("config-bad-url", url = url))),
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_path(path: &str) -> bool {
    let reserved =
        path == "/healthz" || path.starts_with("/_spkfeed") || path.starts_with("/healthz/");
    !reserved
        && path.starts_with('/')
        && path.len() <= 200
        && path.split('/').all(|seg| {
            seg != "."
                && seg != ".."
                && seg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        })
}

/// `/synology/` and `/synology` are the same feed.
pub fn normalize_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Secrets that protect something on their own have to be long enough.
pub fn read_strong_secret(path: &Path) -> Result<String, ConfigError> {
    let secret = read_secret(path)?;
    let plain = secret
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.~".contains(c));
    if secret.len() < 24 || !plain {
        return Err(ConfigError::Invalid(t!(
            "config-weak-secret",
            path = path.display()
        )));
    }
    Ok(secret)
}

static SECRET_DIRS: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// Folders secrets may come from. Deliberately not part of the configuration
/// file: whoever can change that file could otherwise have any readable file
/// sent away as a "token".
pub fn set_secret_dirs(dirs: Vec<PathBuf>) {
    *SECRET_DIRS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = dirs;
}

pub fn default_secret_dirs() -> Vec<PathBuf> {
    ["/run/secrets", "/run/credentials", "/etc/spkfeed/secrets"]
        .map(PathBuf::from)
        .to_vec()
}

fn in_secret_dir(path: &Path) -> std::io::Result<bool> {
    let real = std::fs::canonicalize(path)?;
    let dirs = SECRET_DIRS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(dirs
        .iter()
        .filter_map(|dir| std::fs::canonicalize(dir).ok())
        .any(|dir| real.starts_with(dir)))
}

/// Reads a secret file, trimming whitespace. Refuses empty secrets and files
/// outside the folders for secrets.
pub fn read_secret(path: &Path) -> Result<String, ConfigError> {
    if !in_secret_dir(path).map_err(|source| ConfigError::Read {
        path: path.to_owned(),
        source,
    })? {
        return Err(ConfigError::Invalid(t!(
            "config-secret-folder",
            path = path.display()
        )));
    }
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_owned(),
        source,
    })?;
    let secret = text.trim().to_owned();
    if secret.is_empty() {
        return Err(ConfigError::Invalid(t!(
            "config-empty-secret",
            path = path.display()
        )));
    }
    Ok(secret)
}

/// Durations are written like `30s`, `10m`, `7d` or `1h 30m`.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let mut total = 0u64;
    let mut number = String::new();
    let mut seen = false;
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if c.is_whitespace() && number.is_empty() {
            continue;
        }
        let unit = match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86_400,
            'w' => 604_800,
            _ => return None,
        };
        let value: u64 = number.parse().ok()?;
        total = total.checked_add(value.checked_mul(unit)?)?;
        number.clear();
        seen = true;
    }
    (seen && number.is_empty()).then(|| Duration::from_secs(total))
}

mod duration_serde {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        let text = String::deserialize(deserializer)?;
        super::parse_duration(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid duration: {text}")))
    }
}

/// A duration, or `off`.
mod optional_duration {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
        let text = String::deserialize(d)?;
        if text == "off" {
            return Ok(None);
        }
        match super::parse_duration(&text) {
            Some(value) if !value.is_zero() => Ok(Some(value)),
            _ => Err(serde::de::Error::custom(format!(
                "invalid duration: {text}"
            ))),
        }
    }
}

mod durations {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Duration>, D::Error> {
        Vec::<String>::deserialize(d)?
            .iter()
            .map(|text| {
                super::parse_duration(text)
                    .ok_or_else(|| serde::de::Error::custom(format!("invalid duration: {text}")))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
        [[source]]
        id = "local"
        kind = "directory"
        path = "/srv/spk"

        [[feed]]
        id = "main"
    "#;

    #[test]
    fn minimal_config_is_valid() {
        let config: Config = toml::from_str(MINIMAL).unwrap();
        config.validate().unwrap();
        assert_eq!(config.feeds[0].path, "/");
        assert_eq!(config.cache.refresh_interval, None);
        assert_eq!(config.cache.max_age, Some(Duration::from_secs(3600)));
    }

    #[test]
    fn full_config_parses() {
        let config: Config = toml::from_str(
            r#"
            language = "de"
            [server]
            listen = "127.0.0.1:9000"
            public_urls = ["https://packages.example.com"]
            trusted_proxies = ["2001:db8:2::/48"]
            [cache]
            refresh_interval = "5m"
            [limits]
            link_ttl = "1d"
            [webhook]
            secret_file = "/run/secrets/hook"
            [[source]]
            id = "forgejo"
            kind = "forgejo-packages"
            base_url = "http://git.example.net:3000"
            owner = "example-org"
            token_file = "/run/secrets/token"
            [[source]]
            id = "gh"
            kind = "github-releases"
            repos = ["example/pkg", "example/*"]
            download = "redirect"
            prereleases = true
            [[feed]]
            id = "public"
            path = "/"
            sources = ["gh"]
            [[feed]]
            id = "private"
            path = "/private"
            sources = ["forgejo"]
            secret_file = "/run/secrets/feed"
            allow_from = ["2001:db8:1::/48"]
            beta = "always"
        "#,
        )
        .unwrap();
        config.validate().unwrap();
        assert_eq!(config.limits.link_ttl, Duration::from_secs(86400));
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        assert!(toml::from_str::<Config>("bogus = 1").is_err());
        let typo = MINIMAL.replace(
            "path = \"/srv/spk\"",
            "path = \"/srv/spk\"\n        tokn_file = \"x\"",
        );
        assert!(Config::parse(&typo).is_err());
        assert!(Config::parse(MINIMAL).is_ok());
        let mut config: Config = toml::from_str(MINIMAL).unwrap();
        config.feeds[0].sources.push("missing".into());
        assert!(config.validate().is_err());
        let mut config: Config = toml::from_str(MINIMAL).unwrap();
        config.feeds[0].path = "/../etc".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn allow_from_must_not_contain_a_proxy() {
        let text = |allow: &str| {
            format!(
                "[server]\ntrusted_proxies = [\"2001:db8:a:100::/56\"]\n[[source]]\nid = \"s\"\nkind = \"directory\"\npath = \"/x\"\n[[feed]]\nid = \"f\"\nallow_from = [\"{allow}\"]\n"
            )
        };
        assert!(Config::parse(&text("2001:db8:a::/48")).is_err());
        assert!(Config::parse(&text("2001:db8:a:102::/64")).is_err());
        assert!(Config::parse(&text("2001:db8:b::/48")).is_ok());
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("30s"), Some(Duration::from_secs(30)));
        assert_eq!(parse_duration("1h 30m"), Some(Duration::from_secs(5400)));
        assert_eq!(parse_duration("7d"), Some(Duration::from_secs(604_800)));
        assert_eq!(parse_duration("10"), None);
        assert_eq!(parse_duration("5x"), None);
        assert_eq!(parse_duration(""), None);
    }

    #[test]
    fn shipped_example_parses() {
        Config::parse(include_str!("../config.example.toml")).unwrap();
    }

    #[test]
    fn redirect_needs_public_url() {
        let config: Config = toml::from_str(
            r#"
            [[source]]
            id = "f"
            kind = "forgejo-packages"
            base_url = "http://git.example.net:3000"
            owner = "o"
            download = "redirect"
            [[feed]]
            id = "main"
        "#,
        )
        .unwrap();
        assert!(config.validate().is_err());
    }
}
