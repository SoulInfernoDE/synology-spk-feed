//! Gives up access to everything on disk that is not needed (Landlock). Where
//! the kernel does not offer it, the service runs without, and says so.

use std::path::{Path, PathBuf};

use landlock::{
    ABI, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
    path_beneath_rules,
};

use crate::config::{Config, SourceKind};

/// What the kernel agreed to.
#[derive(Debug, PartialEq, Eq)]
pub enum Sandbox {
    Active,
    Unavailable,
}

/// Has to run before any thread is started, since it applies to the calling
/// thread and those it starts.
pub fn enter(config: &Config, file: &Path, secrets: &[PathBuf]) -> Result<Sandbox, String> {
    let mut read: Vec<PathBuf> = [
        "/etc/resolv.conf",
        "/etc/hosts",
        "/etc/nsswitch.conf",
        "/etc/gai.conf",
        "/etc/localtime",
        "/run/systemd/resolve",
        "/etc/ssl",
        "/etc/pki",
        "/etc/ca-certificates",
        "/usr/share/ca-certificates",
        "/usr/local/share/ca-certificates",
        "/usr/share/zoneinfo",
        "/proc/self",
        "/sys/fs/cgroup",
        "/lib",
        "/usr/lib",
    ]
    .map(PathBuf::from)
    .to_vec();
    read.extend(std::env::var_os("SSL_CERT_FILE").map(PathBuf::from));
    read.extend(file.parent().map(Path::to_owned));
    read.extend(secrets.iter().cloned());
    read.extend(
        config
            .files()
            .iter()
            .filter_map(|f| f.parent().map(Path::to_owned)),
    );
    read.extend(config.sources.iter().filter_map(|s| match &s.kind {
        SourceKind::Directory { path } => Some(path.clone()),
        _ => None,
    }));
    let mut write = Vec::new();
    if config.cache.persist {
        std::fs::create_dir_all(&config.cache.dir).map_err(|e| e.to_string())?;
        write.push(config.cache.dir.clone());
    }
    let abi = ABI::V5;
    let run = || {
        Ruleset::default()
            .handle_access(AccessFs::from_all(abi))?
            .create()?
            .add_rules(path_beneath_rules(
                read.iter().filter(|p| p.exists()),
                AccessFs::ReadFile | AccessFs::ReadDir,
            ))?
            .add_rules(path_beneath_rules(
                &write,
                AccessFs::from_all(abi) & !AccessFs::Execute,
            ))?
            .restrict_self()
    };
    let status = run().map_err(|e: landlock::RulesetError| e.to_string())?;
    Ok(match status.ruleset {
        RulesetStatus::NotEnforced => Sandbox::Unavailable,
        _ => Sandbox::Active,
    })
}
