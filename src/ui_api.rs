//! JSON interface for the web interface of the DSM package. DSM runs it as a
//! CGI program (`ui/api.cgi`) for every request, as the package's own user.
//!
//! Only POST requests of signed-in DSM administrators get an answer. Requests
//! must carry the header `X-SPKFeed: 1`: a browser cannot add it to a request
//! of another site, which protects against cross-site requests. A token is
//! accepted and stored, but never sent back.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{BetaPolicy, Config, SourceKind};
use crate::setup;

const MAX_BODY: usize = 64 * 1024;
const AUTH_CGI: &str = "/usr/syno/synoman/webman/modules/authenticate.cgi";
const LOGIN_CGI: &str = "/usr/syno/synoman/webman/login.cgi";
const CONFIGURED: &str = ".configured";
const TOKEN: &str = "source_token";
const FEED_SECRET: &str = "private_feed";
const LOG: &str = "spkfeed.log";
const STATUS: &str = "status.json";

/// What the interface can change. Mirrors the `SPKFEED_*` variables, so the
/// package and the container are set up the same way.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub kind: String,
    pub url: String,
    pub repos: Vec<String>,
    pub owner: String,
    pub path: String,
    pub prereleases: bool,
    pub beta: String,
    pub private: bool,
    pub public_urls: Vec<String>,
    pub trusted_proxies: Vec<String>,
    pub exclude_versions: Vec<String>,
    pub max_age: String,
    pub port: u16,
}

impl Settings {
    /// Reads them back from a configuration made by `save`.
    fn from_config(config: &Config) -> Self {
        let mut s = Self {
            port: config.server.listen.port(),
            public_urls: config.server.public_urls.clone(),
            trusted_proxies: config
                .server
                .trusted_proxies
                .iter()
                .map(ToString::to_string)
                .collect(),
            max_age: config
                .cache
                .max_age
                .map_or_else(|| "off".to_owned(), |d| duration_text(d.as_secs())),
            ..Self::default()
        };
        if let Some(source) = config.sources.first() {
            s.exclude_versions = source.exclude_versions.iter().cloned().collect();
            match &source.kind {
                SourceKind::ForgejoReleases {
                    base_url,
                    repos,
                    prereleases,
                    ..
                } => {
                    s.kind = "forgejo-releases".into();
                    s.url.clone_from(base_url);
                    s.repos.clone_from(repos);
                    s.prereleases = *prereleases;
                }
                SourceKind::ForgejoPackages {
                    base_url, owner, ..
                } => {
                    s.kind = "forgejo-packages".into();
                    s.url.clone_from(base_url);
                    s.owner.clone_from(owner);
                }
                SourceKind::GithubReleases {
                    api_url,
                    repos,
                    prereleases,
                    ..
                } => {
                    s.kind = "github-releases".into();
                    if api_url != "https://api.github.com" {
                        s.url.clone_from(api_url);
                    }
                    s.repos.clone_from(repos);
                    s.prereleases = *prereleases;
                }
                SourceKind::Directory { path } => {
                    s.kind = "directory".into();
                    s.path = path.display().to_string();
                }
            }
        }
        if let Some(feed) = config.feeds.first() {
            s.private = feed.secret_file.is_some();
            s.beta = match feed.beta {
                BetaPolicy::Channel => "channel",
                BetaPolicy::Always => "always",
                BetaPolicy::Never => "never",
            }
            .into();
        }
        s
    }

    /// The same settings as `SPKFEED_*` variables.
    fn variables(&self, token: bool) -> BTreeMap<&'static str, String> {
        let mut v = BTreeMap::new();
        let mut put = |name: &'static str, value: String| {
            if !value.trim().is_empty() {
                v.insert(name, value);
            }
        };
        put("SPKFEED_SOURCE_KIND", self.kind.clone());
        put("SPKFEED_SOURCE_URL", self.url.clone());
        put("SPKFEED_REPOS", self.repos.join(" "));
        put("SPKFEED_OWNER", self.owner.clone());
        put("SPKFEED_SOURCE_PATH", self.path.clone());
        put("SPKFEED_PRERELEASES", self.prereleases.to_string());
        put("SPKFEED_BETA", self.beta.clone());
        put("SPKFEED_PRIVATE", self.private.to_string());
        put("SPKFEED_PUBLIC_URL", self.public_urls.join(" "));
        put("SPKFEED_TRUSTED_PROXIES", self.trusted_proxies.join(" "));
        put("SPKFEED_EXCLUDE_VERSIONS", self.exclude_versions.join(" "));
        put("SPKFEED_MAX_AGE", self.max_age.clone());
        if self.port != 0 {
            put("SPKFEED_LISTEN", format!("0.0.0.0:{}", self.port));
        }
        if token {
            // Only tells `from_env` that a token file belongs in the source.
            put("SPKFEED_TOKEN", "stored".into());
        }
        v
    }
}

fn duration_text(seconds: u64) -> String {
    match seconds {
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// Entry point of `spkfeed ui-api <var folder>`. Refusals are answered with
/// status 200 as well: DSM replaces the body of an error status with its own page,
/// and the interface could then not say why.
pub fn run(var: &Path) -> ExitCode {
    // DSM links /var/packages/<package>/var to the volume. The service knows the
    // folder by its real path; another spelling would count as a new cache folder.
    let var = &std::fs::canonicalize(var).unwrap_or_else(|_| var.to_owned());
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    // Read the body before any answer: the web server breaks the response of a
    // program that ends without reading what it was sent.
    let length: usize = env("CONTENT_LENGTH").parse().unwrap_or(0);
    let mut body = Vec::with_capacity(length.min(MAX_BODY));
    let _ = std::io::stdin()
        .take(length.min(MAX_BODY) as u64)
        .read_to_end(&mut body);
    if env("REQUEST_METHOD") != "POST" {
        return respond("200 OK", &json!({"ok": false, "error": "method"}));
    }
    if env("HTTP_X_SPKFEED") != "1" {
        return respond("200 OK", &json!({"ok": false, "error": "forbidden"}));
    }
    if length > MAX_BODY {
        return respond("200 OK", &json!({"ok": false, "error": "too_large"}));
    }
    let user = signed_in_user();
    let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
    let users = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    if !is_admin(&user, &groups, &users) {
        return respond("200 OK", &json!({"ok": false, "error": "not_admin"}));
    }
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let answer = handle(var, &request);
    respond("200 OK", &answer)
}

/// Answers one request. Separate from `run` so that it can be tested.
pub fn handle(var: &Path, request: &Value) -> Value {
    crate::config::set_secret_dirs(vec![var.join(setup::SECRETS)]);
    let result = match request["action"].as_str().unwrap_or_default() {
        "state" => state(var),
        "discover" => discover(var, request),
        "save" => save(var, request),
        "log" => Ok(log(var)),
        _ => Err("unknown_action".to_owned()),
    };
    match result {
        Ok(mut value) => {
            value["ok"] = json!(true);
            value
        }
        Err(code) => {
            let (code, detail) = code.split_once(": ").unwrap_or((&code, ""));
            json!({"ok": false, "error": code, "detail": detail})
        }
    }
}

fn respond(status: &str, body: &Value) -> ExitCode {
    let mut out = std::io::stdout().lock();
    let _ = write!(
        out,
        "Status: {status}\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n{body}"
    );
    let _ = out.flush();
    ExitCode::SUCCESS
}

/// The DSM user of the browser session, as DSM's own `authenticate.cgi` says.
fn signed_in_user() -> String {
    let mut token = std::env::var("HTTP_X_SYNO_TOKEN").unwrap_or_default();
    if token.is_empty() {
        // DSM may run without its token check: ask for the session's token.
        let out = run_cgi(
            LOGIN_CGI,
            &[("REQUEST_METHOD", "GET"), ("QUERY_STRING", "")],
        );
        token = serde_json::from_str::<Value>(&out)
            .ok()
            .and_then(|v| v["SynoToken"].as_str().map(str::to_owned))
            .unwrap_or_default();
    }
    if !token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        return String::new();
    }
    let query = format!("SynoToken={token}");
    run_cgi(
        AUTH_CGI,
        &[
            ("REQUEST_METHOD", "GET"),
            ("QUERY_STRING", &query),
            ("HTTP_X_SYNO_TOKEN", &token),
        ],
    )
    .trim()
    .to_owned()
}

fn run_cgi(path: &str, extra: &[(&str, &str)]) -> String {
    let mut command = Command::new(path);
    command
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for (name, value) in std::env::vars() {
        if name.starts_with("HTTP_")
            || matches!(
                name.as_str(),
                "REMOTE_ADDR" | "SERVER_NAME" | "SERVER_PORT" | "HTTPS" | "PATH"
            )
        {
            command.env(name, value);
        }
    }
    for (name, value) in extra {
        command.env(name, value);
    }
    command
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Whether `user` is in the DSM group `administrators`, as member or by its
/// primary group.
pub fn is_admin(user: &str, groups: &str, users: &str) -> bool {
    if user.is_empty()
        || user.len() > 64
        || user
            .chars()
            .any(|c| c == ':' || c == ',' || c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let Some(admins) = groups
        .lines()
        .map(|line| line.split(':').collect::<Vec<_>>())
        .find(|f| f.len() >= 4 && f[0] == "administrators")
    else {
        return false;
    };
    admins[3].split(',').any(|member| member == user)
        || users.lines().any(|line| {
            let f: Vec<&str> = line.split(':').collect();
            f.len() >= 4 && f[0] == user && f[3] == admins[2]
        })
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn state(var: &Path) -> Result<Value, String> {
    let config = Config::load(&var.join("config.toml")).map_err(|e| format!("config: {e}"))?;
    let secret = read_trimmed(&var.join(setup::SECRETS).join(FEED_SECRET));
    let settings = Settings::from_config(&config);
    let feed_path = match (&settings.private, &secret) {
        (true, Some(secret)) => format!("/private/{secret}"),
        _ => "/".to_owned(),
    };
    let status: Value = std::fs::read(var.join(STATUS))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    Ok(json!({
        "configured": var.join(CONFIGURED).exists(),
        "settings": settings,
        "token_set": read_trimmed(&var.join(setup::SECRETS).join(TOKEN)).is_some(),
        "feed_path": feed_path,
        "status": status,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

fn save(var: &Path, request: &Value) -> Result<Value, String> {
    let settings: Settings = serde_json::from_value(request["settings"].clone())
        .map_err(|e| format!("bad_settings: {e}"))?;
    // null: keep the stored token, "": remove it, text: replace it.
    let token = request["token"].as_str().map(str::trim);
    if let Some(t) = token
        && t.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("bad_token".into());
    }
    let secrets = var.join(setup::SECRETS);
    let token_path = secrets.join(TOKEN);
    let keeps = match token {
        Some("") => false,
        Some(_) => true,
        None => token_path.exists(),
    };
    let vars = settings.variables(keeps);
    let lookup = |name: &str| vars.get(name).cloned();
    // A token being removed must not count as stored while the file is built.
    let parked = secrets.join(".removed-token");
    if token == Some("") && token_path.exists() {
        std::fs::rename(&token_path, &parked).map_err(|e| format!("write: {e}"))?;
    }
    let prepared = match setup::from_env(&lookup, var, false) {
        Ok(prepared) => prepared,
        Err(e) => {
            let _ = std::fs::rename(&parked, &token_path);
            return Err(format!("invalid: {e}"));
        }
    };
    let old_port = Config::load(&var.join("config.toml"))
        .map(|c| c.server.listen.port())
        .ok();

    match token {
        Some("") => {
            let _ = std::fs::remove_file(&parked);
        }
        Some(t) => write_private(&secrets, TOKEN, t).map_err(|e| format!("write: {e}"))?,
        None => {}
    }
    let text = format!(
        "# Written by the SPK Feed app. Changes apply while it runs.\n{}",
        prepared.text
    );
    write_private(var, "config.toml", &text).map_err(|e| format!("write: {e}"))?;
    let _ = std::fs::write(var.join(CONFIGURED), b"");
    Ok(json!({
        "restart_needed": old_port.is_some_and(|p| p != prepared.config.server.listen.port()),
    }))
}

fn write_private(dir: &Path, name: &str, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(".new-")
        .permissions(std::fs::Permissions::from_mode(0o600))
        .tempfile_in(dir)?;
    file.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        file.write_all(b"\n")?;
    }
    file.as_file().sync_all()?;
    file.persist(dir.join(name)).map_err(|e| e.error)?;
    Ok(())
}

/// The last lines of the service log, without color codes.
fn log(var: &Path) -> Value {
    let mut text = String::new();
    if let Ok(mut file) = std::fs::File::open(var.join(LOG)) {
        use std::io::Seek as _;
        let length = file.metadata().map_or(0, |m| m.len());
        let _ = file.seek(std::io::SeekFrom::Start(length.saturating_sub(64 * 1024)));
        let mut bytes = Vec::new();
        let _ = file.read_to_end(&mut bytes);
        text = String::from_utf8_lossy(&bytes).into_owned();
    }
    let lines: Vec<String> = text
        .lines()
        .rev()
        .take(200)
        .map(strip_ansi)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    json!({"lines": lines})
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// One repository as the assistant lists it.
#[derive(Serialize)]
struct Repo {
    name: String,
    releases: u64,
    spk: bool,
    latest: Option<String>,
}

/// Tries the address and token and lists the repositories, marking those
/// whose latest releases carry SPK files.
fn discover(var: &Path, request: &Value) -> Result<Value, String> {
    let kind = request["kind"].as_str().unwrap_or_default().to_owned();
    let url = request["url"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .trim_end_matches('/')
        .to_owned();
    let owner = request["owner"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let token = match request["token"].as_str().map(str::trim) {
        Some(t) if !t.is_empty() => Some(t.to_owned()),
        _ => read_trimmed(&var.join(setup::SECRETS).join(TOKEN)),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("internal: {e}"))?;
    runtime.block_on(async move {
        match kind.as_str() {
            "forgejo-releases" | "gitea-releases" | "forgejo-packages" | "gitea-packages" => {
                forgejo_repos(&url, token.as_deref()).await
            }
            "github-releases" => github_repos(&url, &owner, token.as_deref()).await,
            "directory" => directory(&PathBuf::from(request["path"].as_str().unwrap_or_default())),
            _ => Err("bad_kind".to_owned()),
        }
    })
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("spkfeed/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("internal: {e}"))
}

async fn get_json(
    client: &reqwest::Client,
    url: &str,
    auth: Option<String>,
) -> Result<(Value, reqwest::header::HeaderMap), String> {
    let mut request = client.get(url).header("Accept", "application/json");
    if let Some(auth) = auth {
        request = request.header("Authorization", auth);
    }
    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            "timeout".to_owned()
        } else {
            format!("unreachable: {}", crate::source::redact(&e.to_string()))
        }
    })?;
    let status = response.status();
    let headers = response.headers().clone();
    let text = response.text().await.unwrap_or_default();
    match status.as_u16() {
        200..=299 => serde_json::from_str(&text)
            .map(|v| (v, headers))
            .map_err(|_| "not_api".to_owned()),
        401 => Err("token_invalid".into()),
        403 => {
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_owned))
                .unwrap_or_default();
            Err(format!(
                "token_scope: {}",
                message.chars().take(200).collect::<String>()
            ))
        }
        404 => Err("not_found".into()),
        code => Err(format!("http: {code}")),
    }
}

async fn forgejo_repos(url: &str, token: Option<&str>) -> Result<Value, String> {
    if url.is_empty() {
        return Err("bad_url".into());
    }
    let client = client()?;
    let auth = token.map(|t| format!("token {t}"));
    let mut repos: Vec<Repo> = Vec::new();
    for page in 1..=4 {
        let (value, _) = get_json(
            &client,
            &format!("{url}/api/v1/repos/search?limit=50&page={page}"),
            auth.clone(),
        )
        .await?;
        let data = value["data"].as_array().cloned().unwrap_or_default();
        let count = data.len();
        repos.extend(data.iter().filter_map(|r| {
            Some(Repo {
                name: r["full_name"].as_str()?.to_owned(),
                releases: r["release_counter"].as_u64().unwrap_or(0),
                spk: false,
                latest: None,
            })
        }));
        if count < 50 {
            break;
        }
    }
    for repo in repos.iter_mut().filter(|r| r.releases > 0).take(40) {
        if let Ok((value, _)) = get_json(
            &client,
            &format!("{url}/api/v1/repos/{}/releases?limit=5", repo.name),
            auth.clone(),
        )
        .await
        {
            mark_spk(repo, &value, "assets");
        }
    }
    Ok(listing(repos, token.is_some()))
}

async fn github_repos(api: &str, owner: &str, token: Option<&str>) -> Result<Value, String> {
    let api = if api.is_empty() {
        "https://api.github.com"
    } else {
        api
    };
    let client = client()?;
    let auth = token.map(|t| format!("Bearer {t}"));
    let list_url = if owner.is_empty() {
        if token.is_none() {
            return Err("owner_needed".into());
        }
        format!("{api}/user/repos?per_page=100")
    } else {
        format!("{api}/users/{owner}/repos?per_page=100")
    };
    let (value, _) = get_json(&client, &list_url, auth.clone()).await?;
    let mut repos: Vec<Repo> = value
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            Some(Repo {
                name: r["full_name"].as_str()?.to_owned(),
                releases: 0,
                spk: false,
                latest: None,
            })
        })
        .collect();
    for repo in repos.iter_mut().take(40) {
        if let Ok((value, _)) = get_json(
            &client,
            &format!("{api}/repos/{}/releases?per_page=5", repo.name),
            auth.clone(),
        )
        .await
        {
            repo.releases = value.as_array().map_or(0, |a| a.len() as u64);
            mark_spk(repo, &value, "assets");
        }
    }
    Ok(listing(repos, token.is_some()))
}

fn mark_spk(repo: &mut Repo, releases: &Value, assets: &str) {
    for release in releases.as_array().into_iter().flatten() {
        let has = release[assets]
            .as_array()
            .into_iter()
            .flatten()
            .any(|a| a["name"].as_str().is_some_and(|n| n.ends_with(".spk")));
        if has {
            repo.spk = true;
            if repo.latest.is_none() {
                repo.latest = release["tag_name"].as_str().map(str::to_owned);
            }
        }
    }
}

fn listing(mut repos: Vec<Repo>, token: bool) -> Value {
    repos.sort_by(|a, b| b.spk.cmp(&a.spk).then_with(|| a.name.cmp(&b.name)));
    json!({"repos": repos, "with_token": token})
}

fn directory(path: &Path) -> Result<Value, String> {
    let entries = std::fs::read_dir(path).map_err(|e| format!("not_readable: {e}"))?;
    let count = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".spk"))
        .count();
    Ok(json!({"repos": [], "files": count}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUPS: &str = "root:x:0:\nadministrators:x:101:admin,anna\nusers:x:100:\n";
    const USERS: &str = "anna:x:1026:100::/var/services/homes/anna:/bin/sh\nben:x:1027:101::/x:/bin/sh\ncarl:x:1028:100::/x:/bin/sh\n";

    #[test]
    fn only_administrators_get_in() {
        assert!(is_admin("anna", GROUPS, USERS), "member");
        assert!(is_admin("ben", GROUPS, USERS), "primary group");
        assert!(!is_admin("carl", GROUPS, USERS));
        assert!(!is_admin("", GROUPS, USERS));
        assert!(!is_admin("anna,carl", GROUPS, USERS));
        assert!(!is_admin("anna:x", GROUPS, USERS));
        assert!(
            !is_admin("anna", "users:x:100:anna\n", USERS),
            "no such group"
        );
    }

    #[test]
    fn colors_leave_the_log() {
        assert_eq!(
            strip_ansi("\u{1b}[2m2026\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m text"),
            "2026  INFO text"
        );
    }

    #[test]
    fn settings_are_saved_and_read_back() {
        let var = tempfile::tempdir().unwrap();
        let secrets = var.path().join(setup::SECRETS);
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::write(secrets.join(FEED_SECRET), "s3cret-path-long-enough-0123\n").unwrap();
        std::fs::write(
            var.path().join("config.toml"),
            "[server]\nlisten = \"0.0.0.0:8095\"\n[[source]]\nid = \"d\"\nkind = \"directory\"\npath = \"/x\"\n[[feed]]\nid = \"f\"\n",
        )
        .unwrap();
        let settings = Settings {
            kind: "forgejo-releases".into(),
            url: "https://git.example.com".into(),
            repos: vec!["me/one".into(), "me/two".into()],
            prereleases: true,
            beta: "always".into(),
            private: true,
            exclude_versions: vec!["One=0.1.9*".into()],
            max_age: "6h".into(),
            port: 8095,
            ..Settings::default()
        };
        let saved = handle(
            var.path(),
            &json!({"action": "save", "settings": settings, "token": "t0k"}),
        );
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["restart_needed"], false);
        assert_eq!(
            std::fs::read_to_string(secrets.join(TOKEN)).unwrap(),
            "t0k\n"
        );
        let state = handle(var.path(), &json!({"action": "state"}));
        assert_eq!(state["configured"], true);
        assert_eq!(state["token_set"], true);
        assert_eq!(state["feed_path"], "/private/s3cret-path-long-enough-0123");
        let back: Settings = serde_json::from_value(state["settings"].clone()).unwrap();
        assert_eq!(back, settings);
        assert!(
            !state.to_string().contains("t0k"),
            "the token never goes back"
        );

        // Keeping the token, then removing it.
        let kept = handle(var.path(), &json!({"action": "save", "settings": back}));
        assert_eq!(kept["ok"], true);
        assert!(secrets.join(TOKEN).exists());
        let config = std::fs::read_to_string(var.path().join("config.toml")).unwrap();
        assert!(config.contains("token_file"), "{config}");
        let removed = handle(
            var.path(),
            &json!({"action": "save", "settings": settings, "token": ""}),
        );
        assert_eq!(removed["ok"], true);
        assert!(!secrets.join(TOKEN).exists());
        let config = std::fs::read_to_string(var.path().join("config.toml")).unwrap();
        assert!(!config.contains("token_file"), "{config}");
    }

    #[test]
    fn bad_input_changes_nothing() {
        let var = tempfile::tempdir().unwrap();
        std::fs::write(var.path().join("config.toml"), "keep").unwrap();
        for request in [
            json!({"action": "save", "settings": {"kind": "forgejo-releases"}}),
            json!({"action": "save", "settings": {"kind": "ftp"}}),
            json!({"action": "save", "settings": {"kind": "directory", "path": "/x", "exclude_versions": ["no-equals"]}}),
            json!({"action": "save", "settings": {"kind": "directory", "path": "/x"}, "token": "a b"}),
            json!({"action": "nothing"}),
        ] {
            let answer = handle(var.path(), &request);
            assert_eq!(answer["ok"], false, "{request}");
        }
        assert_eq!(
            std::fs::read_to_string(var.path().join("config.toml")).unwrap(),
            "keep"
        );
        assert!(!var.path().join(CONFIGURED).exists());
    }
}
