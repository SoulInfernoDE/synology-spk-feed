//! Setup without a configuration file. Container managers such as Synology
//! Container Manager offer variables and folders, but no files: one source and
//! one feed are then described by `SPKFEED_*` variables, and the secrets live
//! in the data folder.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::config::{self, Config};
use crate::t;

/// A setting that can be given as a variable, with the value that counts as
/// not given (the image shows it as a starting point).
pub struct Setting {
    pub name: &'static str,
    pub default: Option<&'static str>,
}

pub const SETTINGS: &[Setting] = &[
    Setting {
        name: "SPKFEED_SOURCE_KIND",
        default: Some("forgejo-releases"),
    },
    Setting {
        name: "SPKFEED_SOURCE_URL",
        default: None,
    },
    Setting {
        name: "SPKFEED_REPOS",
        default: None,
    },
    Setting {
        name: "SPKFEED_OWNER",
        default: None,
    },
    Setting {
        name: "SPKFEED_SOURCE_PATH",
        default: None,
    },
    Setting {
        name: "SPKFEED_TOKEN",
        default: None,
    },
    Setting {
        name: "SPKFEED_PRERELEASES",
        default: Some("false"),
    },
    Setting {
        name: "SPKFEED_PRIVATE",
        default: Some("true"),
    },
    Setting {
        name: "SPKFEED_BETA",
        default: Some("channel"),
    },
    Setting {
        name: "SPKFEED_PUBLIC_URL",
        default: None,
    },
    Setting {
        name: "SPKFEED_TRUSTED_PROXIES",
        default: None,
    },
    Setting {
        name: "SPKFEED_EXCLUDE_VERSIONS",
        default: None,
    },
    Setting {
        name: "SPKFEED_LISTEN",
        default: Some("0.0.0.0:8080"),
    },
    Setting {
        name: "SPKFEED_MAX_AGE",
        default: Some("1h"),
    },
];

/// Written into empty fields of the image, because Container Manager wants a
/// value in every field. Means "not given".
pub const PLACEHOLDER: &str = "-";

/// Folder below the data folder that holds the secrets.
pub const SECRETS: &str = "secrets";
const TOKEN_FILE: &str = "source_token";
const FEED_FILE: &str = "private_feed";
const FEED_PATH: &str = "/private";

/// The value of a variable, or `None` if it is missing, empty or the placeholder.
fn given(lookup: &dyn Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    let value = lookup(name)?;
    let value = value.trim();
    (!value.is_empty() && value != PLACEHOLDER).then(|| value.to_owned())
}

/// Variables that would change something although a configuration file is in
/// use. A variable that only repeats the default changes nothing.
pub fn conflicting(lookup: &dyn Fn(&str) -> Option<String>) -> Vec<&'static str> {
    SETTINGS
        .iter()
        .filter(|s| given(lookup, s.name).is_some_and(|v| Some(v.as_str()) != s.default))
        .map(|s| s.name)
        .collect()
}

/// A configuration made from variables, and what is worth telling.
pub struct Prepared {
    pub config: Config,
    /// Lines for the log.
    pub notes: Vec<String>,
    /// Lines for the log that ask for something to be done.
    pub warnings: Vec<String>,
    /// The configuration as a file, for the package's web interface.
    pub text: String,
    /// Address to enter in Package Center, if it is known completely.
    pub feed_address: Option<String>,
}

fn flag(lookup: &dyn Fn(&str) -> Option<String>, setting: &Setting) -> Result<bool, String> {
    let value = given(lookup, setting.name)
        .or_else(|| setting.default.map(str::to_owned))
        .unwrap_or_default();
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" | "on" => Ok(true),
        "false" | "no" | "0" | "off" => Ok(false),
        _ => Err(t!("setup-bad-flag", name = setting.name, value = value)),
    }
}

fn setting(name: &str) -> &'static Setting {
    SETTINGS
        .iter()
        .find(|s| s.name == name)
        .unwrap_or(&SETTINGS[0])
}

fn list(text: &str) -> Vec<toml::Value> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|item| !item.is_empty())
        .map(|item| toml::Value::String(item.to_owned()))
        .collect()
}

/// Builds the configuration. With `write`, a token given as a variable is kept
/// in the data folder and a missing feed secret is created there.
pub fn from_env(
    lookup: &dyn Fn(&str) -> Option<String>,
    data_dir: &Path,
    write: bool,
) -> Result<Prepared, String> {
    let get = |name: &str| given(lookup, name);
    let need = |name: &'static str| get(name).ok_or_else(|| t!("setup-missing", name = name));
    let secrets = data_dir.join(SECRETS);
    let mut notes = Vec::new();
    let mut warnings = Vec::new();

    let kind = get("SPKFEED_SOURCE_KIND")
        .or_else(|| setting("SPKFEED_SOURCE_KIND").default.map(str::to_owned))
        .unwrap_or_default();
    let mut source = toml::Table::new();
    source.insert("id".into(), "source".into());
    source.insert("kind".into(), kind.clone().into());
    let takes_token = match kind.as_str() {
        "forgejo-releases" | "gitea-releases" => {
            source.insert("base_url".into(), need("SPKFEED_SOURCE_URL")?.into());
            source.insert(
                "repos".into(),
                toml::Value::Array(list(&need("SPKFEED_REPOS")?)),
            );
            source.insert(
                "prereleases".into(),
                flag(lookup, setting("SPKFEED_PRERELEASES"))?.into(),
            );
            true
        }
        "forgejo-packages" | "gitea-packages" => {
            source.insert("base_url".into(), need("SPKFEED_SOURCE_URL")?.into());
            source.insert("owner".into(), need("SPKFEED_OWNER")?.into());
            true
        }
        "github-releases" => {
            if let Some(url) = get("SPKFEED_SOURCE_URL") {
                source.insert("api_url".into(), url.into());
            }
            source.insert(
                "repos".into(),
                toml::Value::Array(list(&need("SPKFEED_REPOS")?)),
            );
            source.insert(
                "prereleases".into(),
                flag(lookup, setting("SPKFEED_PRERELEASES"))?.into(),
            );
            true
        }
        "directory" => {
            source.insert("path".into(), need("SPKFEED_SOURCE_PATH")?.into());
            false
        }
        _ => return Err(t!("setup-bad-kind", value = kind)),
    };

    if takes_token {
        let path = secrets.join(TOKEN_FILE);
        match get("SPKFEED_TOKEN") {
            Some(token) => {
                if write {
                    let stored = std::fs::read_to_string(&path).ok();
                    if stored.as_deref().map(str::trim) != Some(token.as_str()) {
                        write_secret(&secrets, TOKEN_FILE, &token).map_err(|e| {
                            t!("setup-write-failed", path = path.display(), error = e)
                        })?;
                        notes.push(t!("setup-token-stored"));
                    }
                    warnings.push(t!("setup-token-variable"));
                }
                source.insert("token_file".into(), path.display().to_string().into());
            }
            None if path.exists() => {
                source.insert("token_file".into(), path.display().to_string().into());
            }
            None => {}
        }
    }

    if let Some(entries) = get("SPKFEED_EXCLUDE_VERSIONS") {
        source.insert(
            "exclude_versions".into(),
            toml::Value::Array(list(&entries)),
        );
    }

    let private = flag(lookup, setting("SPKFEED_PRIVATE"))?;
    let mut feed = toml::Table::new();
    feed.insert("id".into(), "feed".into());
    feed.insert(
        "beta".into(),
        get("SPKFEED_BETA")
            .unwrap_or_else(|| "channel".to_owned())
            .into(),
    );
    let feed_secret = secrets.join(FEED_FILE);
    if private {
        feed.insert("path".into(), FEED_PATH.into());
        feed.insert(
            "secret_file".into(),
            feed_secret.display().to_string().into(),
        );
        if write && !feed_secret.exists() {
            let secret = crate::sign::random_secret().map_err(|e| e.to_string())?;
            write_secret(&secrets, FEED_FILE, &secret).map_err(|e| {
                t!(
                    "setup-write-failed",
                    path = feed_secret.display(),
                    error = e
                )
            })?;
            notes.push(t!("setup-feed-created"));
        }
    } else {
        feed.insert("path".into(), "/".into());
    }

    let mut server = toml::Table::new();
    if let Some(listen) = get("SPKFEED_LISTEN") {
        server.insert("listen".into(), listen.into());
    }
    let public_urls = get("SPKFEED_PUBLIC_URL")
        .map(|v| list(&v))
        .unwrap_or_default();
    server.insert(
        "public_urls".into(),
        toml::Value::Array(public_urls.clone()),
    );
    server.insert(
        "trusted_proxies".into(),
        toml::Value::Array(
            get("SPKFEED_TRUSTED_PROXIES")
                .map(|v| list(&v))
                .unwrap_or_default(),
        ),
    );
    let mut cache = toml::Table::new();
    cache.insert("dir".into(), data_dir.display().to_string().into());
    cache.insert(
        "max_age".into(),
        get("SPKFEED_MAX_AGE")
            .unwrap_or_else(|| "1h".to_owned())
            .into(),
    );

    let mut document = toml::Table::new();
    document.insert("server".into(), server.into());
    document.insert("cache".into(), cache.into());
    document.insert("source".into(), toml::Value::Array(vec![source.into()]));
    document.insert("feed".into(), toml::Value::Array(vec![feed.into()]));
    let text = toml::to_string(&document).map_err(|e| e.to_string())?;
    let config = Config::parse(&text).map_err(|e| t!("setup-invalid", error = e))?;

    let feed_address = if private {
        config::read_strong_secret(&feed_secret).ok().map(|secret| {
            let base = public_urls
                .first()
                .and_then(toml::Value::as_str)
                .map_or_else(|| t!("setup-address-placeholder"), str::to_owned);
            format!("{}{FEED_PATH}/{secret}", base.trim_end_matches('/'))
        })
    } else {
        None
    };
    Ok(Prepared {
        config,
        notes,
        warnings,
        text,
        feed_address,
    })
}

/// Writes a secret so that it is complete or not there at all, readable by
/// this user only.
fn write_secret(dir: &Path, name: &str, value: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(".new-")
        .permissions(std::fs::Permissions::from_mode(0o600))
        .tempfile_in(dir)?;
    file.write_all(value.as_bytes())?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(dir.join(name)).map_err(|e| e.error)?;
    Ok(())
}

/// Why the data would not survive a new container.
#[derive(Debug, PartialEq, Eq)]
pub enum Storage {
    /// A volume that Docker made because no folder was chosen.
    Volume,
    /// Inside the container itself.
    Container,
}

/// Looks at `/proc/self/mountinfo` for the mount that holds `dir`.
pub fn storage_problem(dir: &Path, mountinfo: &str) -> Option<Storage> {
    let mut best: Option<(PathBuf, String)> = None;
    for line in mountinfo.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let (Some(root), Some(point)) = (fields.get(3), fields.get(4)) else {
            continue;
        };
        let point = PathBuf::from(unescape(point));
        let longer = best
            .as_ref()
            .is_none_or(|(b, _)| point.as_os_str().len() >= b.as_os_str().len());
        if dir.starts_with(&point) && longer {
            best = Some((point, unescape(root)));
        }
    }
    let (point, root) = best?;
    if point == Path::new("/") {
        Some(Storage::Container)
    } else if root.contains("docker/volumes/") && root.ends_with("/_data") {
        Some(Storage::Volume)
    } else {
        None
    }
}

/// mountinfo writes space, tab, newline and backslash as octal escapes.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let code: String = chars.by_ref().take(3).collect();
            match u8::from_str_radix(&code, 8) {
                Ok(byte) => out.push(char::from(byte)),
                Err(_) => {
                    out.push('\\');
                    out.push_str(&code);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether the process runs in a container.
pub fn in_container() -> bool {
    Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn only_real_changes_conflict_with_a_file() {
        let lookup = vars(&[
            ("SPKFEED_SOURCE_URL", "-"),
            ("SPKFEED_REPOS", " "),
            ("SPKFEED_BETA", "channel"),
            ("SPKFEED_PRIVATE", "true"),
            ("SPKFEED_LANGUAGE", "de"),
            ("SPKFEED_TOKEN", "abc"),
            ("SPKFEED_MAX_AGE", "1d"),
        ]);
        assert_eq!(conflicting(&lookup), ["SPKFEED_TOKEN", "SPKFEED_MAX_AGE"]);
        assert!(conflicting(&vars(&[])).is_empty());
    }

    #[test]
    fn mountinfo_tells_volumes_folders_and_the_container_apart() {
        let info = "\
22 1 0:20 / / rw - overlay overlay rw
23 22 0:21 /@docker/volumes/5e52b42f/_data /var/cache/spkfeed rw - btrfs /dev/sdb1 rw
24 22 0:21 /docker/spk\\040feed /data rw - btrfs /dev/sdb1 rw
25 22 0:21 /docker/x /data/sub rw - btrfs /dev/sdb1 rw
26 22 0:21 /docker/app/_data /bound rw - btrfs /dev/sdb1 rw";
        let dir = |p: &str| storage_problem(Path::new(p), info);
        assert_eq!(dir("/var/cache/spkfeed"), Some(Storage::Volume));
        assert_eq!(dir("/data"), None);
        assert_eq!(dir("/data/sub/x"), None);
        assert_eq!(
            dir("/bound"),
            None,
            "a folder that happens to be called _data"
        );
        assert_eq!(dir("/elsewhere"), Some(Storage::Container));
        assert_eq!(unescape("/a\\040b\\134"), "/a b\\");
    }
}
