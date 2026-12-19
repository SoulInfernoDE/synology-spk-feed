//! Command line entry point of spkfeed.

use std::collections::BTreeSet;
use std::io::IsTerminal as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::{Arg, ArgAction, Command};

use spkfeed::catalog::Indexer;
use spkfeed::config::Config;
use spkfeed::source::Source;
use spkfeed::{App, Reload, config, export, i18n, privileges, sandbox, setup, sign, t, watch};

const DEFAULT_CONFIG: &str = "/etc/spkfeed/config.toml";

fn cli() -> Command {
    let config = Arg::new("config")
        .short('c')
        .long("config")
        .env("SPKFEED_CONFIG")
        .default_value(DEFAULT_CONFIG)
        .value_parser(clap::value_parser!(PathBuf))
        .help(t!("cli-config"));
    Command::new("spkfeed")
        .version(env!("CARGO_PKG_VERSION"))
        .about(t!("cli-about"))
        .subcommand_required(false)
        .arg(config.clone().global(true))
        .subcommand(Command::new("serve").about(t!("cli-serve")))
        .subcommand(Command::new("check").about(t!("cli-check")))
        .subcommand(Command::new("scan").about(t!("cli-scan")))
        .subcommand(
            Command::new("export")
                .about(t!("cli-export"))
                .arg(
                    Arg::new("feed")
                        .long("feed")
                        .required(true)
                        .help(t!("cli-export-feed")),
                )
                .arg(
                    Arg::new("out")
                        .long("out")
                        .required(true)
                        .value_parser(clap::value_parser!(PathBuf))
                        .help(t!("cli-export-out")),
                )
                .arg(
                    Arg::new("base-url")
                        .long("base-url")
                        .required(true)
                        .help(t!("cli-export-base")),
                )
                .arg(
                    Arg::new("beta")
                        .long("beta")
                        .action(ArgAction::SetTrue)
                        .help(t!("cli-export-beta")),
                ),
        )
        .subcommand(
            Command::new("healthcheck")
                .about(t!("cli-healthcheck"))
                .arg(Arg::new("url").long("url").help(t!("cli-healthcheck-url"))),
        )
        .subcommand(Command::new("gen-secret").about(t!("cli-gen-secret")))
        .subcommand(
            Command::new("ui-api")
                .about(t!("cli-ui-api"))
                .hide(true)
                .arg(
                    Arg::new("var")
                        .required(true)
                        .value_parser(clap::value_parser!(PathBuf)),
                ),
        )
}

/// Where the configuration comes from.
#[derive(Clone)]
enum Origin {
    File(PathBuf),
    /// `SPKFEED_*` variables, secrets in the data folder.
    Variables(PathBuf),
}

impl Origin {
    fn load(&self, write: bool) -> Result<setup::Prepared, String> {
        match self {
            Self::File(path) => Config::load(path)
                .map(|config| setup::Prepared {
                    config,
                    notes: Vec::new(),
                    warnings: Vec::new(),
                    text: String::new(),
                    feed_address: None,
                })
                .map_err(|e| e.to_string()),
            Self::Variables(dir) => setup::from_env(&|name| std::env::var(name).ok(), dir, write),
        }
    }
}

fn main() -> ExitCode {
    i18n::init(std::env::var("SPKFEED_LANGUAGE").ok().as_deref());
    let matches = cli().get_matches();
    let config_path: PathBuf = matches
        .get_one::<PathBuf>("config")
        .cloned()
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG));

    if let Some(("ui-api", sub)) = matches.subcommand() {
        let var = sub.get_one::<PathBuf>("var").cloned().unwrap_or_default();
        return spkfeed::ui_api::run(&var);
    }

    if matches.subcommand_name() == Some("gen-secret") {
        return match sign::random_secret() {
            Ok(secret) => {
                println!("{secret}");
                ExitCode::SUCCESS
            }
            Err(error) => fail(&error.to_string()),
        };
    }

    // A file named on the command line has to be there. Otherwise a missing
    // file means: the settings come from variables.
    let named = matches.value_source("config") == Some(clap::parser::ValueSource::CommandLine);
    let origin = if named || config_path.exists() {
        let lookup = |name: &str| std::env::var(name).ok();
        let conflicts = setup::conflicting(&lookup);
        if !conflicts.is_empty() {
            return fail(&t!(
                "setup-conflict",
                path = config_path.display(),
                names = conflicts.join(", ")
            ));
        }
        Origin::File(config_path.clone())
    } else {
        Origin::Variables(config::default_cache_dir())
    };

    // Read as the user who started spkfeed: root may read more than spkfeed.
    let data_dir = match &origin {
        Origin::File(path) => match Config::load(path) {
            Ok(config) => {
                if std::env::var_os("SPKFEED_LANGUAGE").is_none()
                    && let Some(language) = &config.language
                {
                    i18n::set_language(language);
                }
                config.cache.persist.then(|| config.cache.dir.clone())
            }
            Err(error) => return fail(&error.to_string()),
        },
        Origin::Variables(dir) => Some(dir.clone()),
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("SPKFEED_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        // Container Manager shows the log as text, color codes included.
        .with_ansi(std::io::stdout().is_terminal() && !setup::in_container())
        .init();

    // Only in a container: on a host, root is an administrator running a
    // command, and the folders belong to the service (systemd DynamicUser).
    if setup::in_container() {
        match privileges::drop_root(data_dir.as_deref()) {
            Ok(privileges::Outcome::Dropped { group }) => {
                tracing::debug!("{}", t!("privileges-dropped", id = privileges::ID));
                if let (Some(group), Some(dir)) = (group, &data_dir) {
                    tracing::info!(
                        "{}",
                        t!("privileges-acl-group", path = dir.display(), group = group)
                    );
                }
            }
            Ok(privileges::Outcome::NotRoot) => {}
            Err(error) => return fail(&error),
        }
    }

    let mut secret_dirs: Vec<PathBuf> = match std::env::var_os("SPKFEED_SECRETS_DIRS") {
        Some(list) => std::env::split_paths(&list).collect(),
        None => config::default_secret_dirs(),
    };
    if let Origin::Variables(dir) = &origin {
        secret_dirs.push(dir.join(setup::SECRETS));
    }
    config::set_secret_dirs(secret_dirs.clone());

    let serving = matches!(matches.subcommand_name(), None | Some("serve"));
    let write = !matches!(matches.subcommand_name(), Some("healthcheck"));
    let prepared = match origin.load(write) {
        Ok(prepared) => prepared,
        Err(error) => return fail(&error),
    };
    let config = prepared.config;
    if serving {
        for note in &prepared.notes {
            tracing::info!("{note}");
        }
        for warning in &prepared.warnings {
            tracing::warn!("{warning}");
        }
        if let Some(address) = &prepared.feed_address {
            tracing::info!("{}", t!("setup-feed-address", address = address));
        }
        warn_about_storage(&config);
    }

    // Before any thread exists, and only for the service. Not on by default as
    // long as it has not been tested on a kernel that offers it.
    if std::env::var_os("SPKFEED_SANDBOX").is_some_and(|v| v == "landlock") && serving {
        match sandbox::enter(&config, &config_path, &secret_dirs) {
            Ok(sandbox::Sandbox::Active) => tracing::info!("{}", t!("sandbox-active")),
            Ok(sandbox::Sandbox::Unavailable) => tracing::info!("{}", t!("sandbox-unavailable")),
            Err(error) => return fail(&t!("sandbox-failed", error = error)),
        }
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(&error.to_string()),
    };
    let result = runtime.block_on(async {
        match matches.subcommand() {
            Some(("check", _)) => check(&config),
            Some(("scan", _)) => scan(&config).await,
            Some(("export", sub)) => {
                let feed = sub.get_one::<String>("feed").cloned().unwrap_or_default();
                let out = sub.get_one::<PathBuf>("out").cloned().unwrap_or_default();
                let base = sub
                    .get_one::<String>("base-url")
                    .cloned()
                    .unwrap_or_default();
                let indexer = build_indexer(&config)?;
                indexer.refresh().await;
                export::run(&config, &indexer, &feed, &out, &base, sub.get_flag("beta"))
                    .await
                    .map_err(|e| e.to_string())
            }
            Some(("healthcheck", sub)) => healthcheck(&config, sub.get_one::<String>("url")).await,
            _ => serve(config, origin.clone()).await,
        }
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => fail(&message),
    }
}

/// Data in a volume that Docker made, or inside the container, is gone with
/// the next new container: the feed address would change then.
fn warn_about_storage(config: &Config) {
    if !config.cache.persist || !setup::in_container() {
        return;
    }
    let Ok(mountinfo) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return;
    };
    let dir = &config.cache.dir;
    match setup::storage_problem(dir, &mountinfo) {
        Some(setup::Storage::Volume) => {
            tracing::warn!("{}", t!("setup-storage-volume", path = dir.display()));
        }
        Some(setup::Storage::Container) => {
            tracing::warn!("{}", t!("setup-storage-container", path = dir.display()));
        }
        None => {}
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("spkfeed: {message}");
    ExitCode::FAILURE
}

fn build_indexer(config: &Config) -> Result<Arc<Indexer>, String> {
    spkfeed::build_indexer(config, spkfeed::build_store(config)?)
}

fn check(config: &Config) -> Result<(), String> {
    for source in &config.sources {
        Source::new(source).map_err(|e| e.to_string())?;
    }
    let feeds = config.feeds.iter().filter_map(|f| f.secret_file.as_ref());
    let hook = config.webhook.iter().map(|w| &w.secret_file);
    for path in feeds.chain(hook) {
        config::read_strong_secret(path).map_err(|e| e.to_string())?;
    }
    if let Some(path) = &config.server.signing_key_file {
        config::read_secret(path).map_err(|e| e.to_string())?;
    }
    for advice in config.advice() {
        println!("{}", t!("advice", text = advice));
    }
    println!(
        "{}",
        t!(
            "check-ok",
            sources = config.sources.len(),
            feeds = config.feeds.len()
        )
    );
    Ok(())
}

async fn scan(config: &Config) -> Result<(), String> {
    let indexer = build_indexer(config)?;
    indexer.refresh().await;
    let catalog = indexer.catalog().await;
    for entry in &catalog.entries {
        println!(
            "{}\t{}\t{}\t{}\t{}{}",
            indexer.sources[entry.source].id,
            entry.meta.package,
            entry.meta.version,
            entry.meta.archs.join(","),
            entry
                .meta
                .info
                .get("os_min_ver")
                .map_or("-", String::as_str),
            if entry.beta { "\tbeta" } else { "" }
        );
    }
    Ok(())
}

async fn healthcheck(config: &Config, url: Option<&String>) -> Result<(), String> {
    let url = match url {
        Some(url) => url.clone(),
        None => {
            let port = config.server.listen.port();
            let scheme = if config.server.tls.is_some() {
                "https"
            } else {
                "http"
            };
            format!("{scheme}://127.0.0.1:{port}/healthz")
        }
    };
    // Only for the local probe: the certificate is issued for the public name, not 127.0.0.1.
    let local = url.starts_with("https://127.0.0.1:") || url.starts_with("https://localhost:");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .tls_danger_accept_invalid_certs(local)
        .build()
        .map_err(|e| e.to_string())?;
    match client.get(&url).send().await {
        Ok(response) if response.status().is_success() => Ok(()),
        Ok(response) => Err(format!("HTTP {}", response.status())),
        Err(error) => Err(error.to_string()),
    }
}

async fn serve(config: Config, origin: Origin) -> Result<(), String> {
    let app = App::new(config.clone())?;

    let handle = axum_server::Handle::new();
    tokio::spawn({
        let handle = handle.clone();
        async move {
            shutdown_signal().await;
            tracing::info!("{}", t!("server-stopping"));
            handle.graceful_shutdown(Some(Duration::from_secs(10)));
        }
    });

    let listen: SocketAddr = config.server.listen;
    let make_service = app
        .router()
        .into_make_service_with_connect_info::<SocketAddr>();
    tracing::info!(
        "{}",
        t!(
            "server-listening",
            address = listen,
            tls = if config.server.tls.is_some() {
                "TLS"
            } else {
                "HTTP"
            }
        )
    );
    tokio::spawn(requests(Arc::clone(&app)));
    let result = match &config.server.tls {
        Some(tls) => {
            let rustls =
                axum_server::tls_rustls::RustlsConfig::from_pem_file(&tls.cert_file, &tls.key_file)
                    .await
                    .map_err(|e| t!("tls-load-failed", error = e))?;
            tokio::spawn(live(app, origin, Some((rustls.clone(), tls.clone()))));
            let mut server = axum_server::bind_rustls(listen, rustls)
                .handle(handle)
                .first_request_timeout(Duration::from_secs(15));
            tune(server.http_builder());
            server.serve(make_service).await
        }
        None => {
            tokio::spawn(live(app, origin, None));
            let mut server = axum_server::bind(listen)
                .handle(handle)
                .first_request_timeout(Duration::from_secs(15));
            tune(server.http_builder());
            server.serve(make_service).await
        }
    };
    result.map_err(|e| e.to_string())
}

/// Slow clients may not hold connections open forever.
fn tune(builder: &mut hyper_util::server::conn::auto::Builder<hyper_util::rt::TokioExecutor>) {
    builder
        .http1()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(Duration::from_secs(15))
        .max_buf_size(64 * 1024);
    builder
        .http2()
        .timer(hyper_util::rt::TokioTimer::new())
        .max_concurrent_streams(64)
        .max_header_list_size(32 * 1024)
        .keep_alive_interval(Some(Duration::from_secs(30)));
}

type TlsFiles = (axum_server::tls_rustls::RustlsConfig, config::Tls);

/// Reads the sources at once when the app of the DSM package asks for it. The
/// kernel reports the file with the request.
async fn requests(app: Arc<App>) {
    let Some(status) = std::env::var_os("SPKFEED_STATUS_FILE").map(PathBuf::from) else {
        return;
    };
    let path = status.with_file_name(spkfeed::ui_api::REQUEST);
    let asked = Arc::new(tokio::sync::Notify::new());
    let notify = Arc::clone(&asked);
    let _watching = match watch::files(&BTreeSet::from([path.clone()]), move || notify.notify_one())
    {
        Ok(watch) => watch,
        Err(error) => {
            tracing::warn!(
                "{}",
                t!("watch-failed", path = path.display(), error = error)
            );
            return;
        }
    };
    loop {
        asked.notified().await;
        // Several requests at once are answered by one refresh, for the last.
        if let Ok(request) = std::fs::read_to_string(&path) {
            app.refresh_now(request.trim()).await;
        }
    }
}

/// Applies changes to the configuration, secrets and certificates while the
/// service runs. Woken by the kernel or by SIGHUP, never by a timer.
async fn live(app: Arc<App>, origin: Origin, tls: Option<TlsFiles>) {
    let changed = Arc::new(tokio::sync::Notify::new());
    let subscribe = || {
        let mut files = app.files();
        if let Origin::File(path) = &origin {
            files.insert(path.clone());
        }
        let changed = Arc::clone(&changed);
        watch::files(&files, move || changed.notify_one())
            .inspect_err(|e| {
                let path = match &origin {
                    Origin::File(path) | Origin::Variables(path) => path.display(),
                };
                tracing::warn!("{}", t!("watch-failed", path = path, error = e));
            })
            .ok()
    };
    let mut watching = subscribe();
    #[cfg(unix)]
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
    loop {
        #[cfg(unix)]
        let signal = async {
            match &mut hangup {
                Some(signal) => {
                    signal.recv().await;
                }
                None => std::future::pending().await,
            }
        };
        #[cfg(not(unix))]
        let signal = std::future::pending::<()>();
        tokio::select! {
            () = changed.notified() => {}
            () = signal => app.refresh(),
        }
        // Editors save in several steps.
        tokio::time::sleep(Duration::from_secs(1)).await;
        // Variables cannot change while the container runs; only files can.
        let result = match origin.load(false) {
            Ok(prepared) => app.reload(prepared.config).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(Reload::Unchanged) => continue,
            Ok(Reload::Applied) => {
                tracing::info!("{}", t!("reload-done"));
                drop(std::mem::replace(&mut watching, subscribe()));
            }
            Err(error) => {
                tracing::warn!("{}", t!("reload-failed", error = error));
                continue;
            }
        }
        if let Some((rustls, files)) = &tls {
            match rustls
                .reload_from_pem_file(&files.cert_file, &files.key_file)
                .await
            {
                Ok(()) => tracing::info!("{}", t!("tls-reloaded")),
                Err(error) => tracing::warn!("{}", t!("tls-load-failed", error = error)),
            }
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}
