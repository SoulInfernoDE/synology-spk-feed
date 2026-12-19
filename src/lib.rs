//! spkfeed: a small, self-hosted package source for Synology Package Center.

#![forbid(unsafe_code)]

pub mod arch;
pub mod catalog;
pub mod config;
pub mod export;
pub mod feed;
pub mod i18n;
pub mod privileges;
pub mod sandbox;
pub mod server;
pub mod setup;
pub mod sign;
pub mod source;
pub mod spk;
pub mod ui_api;
pub mod version;
pub mod watch;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::response::Response;
use sha2::{Digest as _, Sha256};
use tokio::task::AbortHandle;
use tower::ServiceExt as _;

use crate::catalog::{Indexer, Schedule, Store};
use crate::config::Config;
use crate::sign::Signer;
use crate::source::Source;

pub fn build_store(config: &Config) -> Result<Arc<Store>, String> {
    let dir = config.cache.persist.then(|| config.cache.dir.clone());
    Store::new(dir).map(Arc::new).map_err(|e| {
        t!(
            "cache-dir-failed",
            path = config.cache.dir.display(),
            error = e
        )
    })
}

/// First pause before a source that could not be read is tried again.
const RETRY: Duration = Duration::from_secs(30);

pub fn build_indexer(config: &Config, store: Arc<Store>) -> Result<Arc<Indexer>, String> {
    indexer_with_retry(config, store, RETRY)
}

fn indexer_with_retry(
    config: &Config,
    store: Arc<Store>,
    retry: Duration,
) -> Result<Arc<Indexer>, String> {
    let sources = config
        .sources
        .iter()
        .map(Source::new)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let schedule = Schedule {
        interval: config.cache.refresh_interval,
        recheck: config.cache.recheck.clone(),
        max_age: config.cache.max_age,
        retry: Some(retry),
    };
    let indexer = Indexer::new(sources, store, schedule, config.limits.max_spk_bytes);
    // Set by the DSM package for its web interface.
    if let Some(path) = std::env::var_os("SPKFEED_STATUS_FILE") {
        indexer.set_status_file(path.into());
    }
    Ok(indexer)
}

fn signer(config: &Config) -> Result<Signer, String> {
    let result = match &config.server.signing_key_file {
        Some(path) => Signer::from_hex(&config::read_secret(path).map_err(|e| e.to_string())?),
        None if config.cache.persist => {
            Signer::load_or_create(&config.cache.dir.join("signing.key"))
        }
        None => Signer::random(),
    };
    result.map_err(|e| t!("signing-key-failed", error = e))
}

/// One configuration in use, with its background tasks.
struct Running {
    config: Config,
    /// Settings and the content of all files they refer to.
    digest: Vec<u8>,
    sources: Vec<u8>,
    indexer: Arc<Indexer>,
    router: Router,
    tasks: Vec<AbortHandle>,
}

impl Drop for Running {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// What a reload did.
#[derive(Debug, PartialEq, Eq)]
pub enum Reload {
    Unchanged,
    Applied,
}

/// The service. Its configuration can be replaced while it runs.
pub struct App {
    store: Arc<Store>,
    signer: Arc<Signer>,
    running: RwLock<Arc<Running>>,
    reloading: tokio::sync::Mutex<()>,
    retry: Duration,
}

fn digest(config: &Config) -> Vec<u8> {
    hash(&format!("{config:?}"), config.files())
}

fn sources_digest(config: &Config) -> Vec<u8> {
    hash(&format!("{:?}", config.sources), config.source_files())
}

fn hash(settings: &str, files: BTreeSet<PathBuf>) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(settings);
    for file in files {
        hasher.update(file.to_string_lossy().as_bytes());
        hasher.update(std::fs::read(&file).unwrap_or_default());
    }
    hasher.finalize().to_vec()
}

impl App {
    /// Must run inside a Tokio runtime.
    pub fn new(config: Config) -> Result<Arc<Self>, String> {
        Self::with_retry(config, RETRY)
    }

    /// Like `new`, with another first pause before a failed source is tried again.
    pub fn with_retry(config: Config, retry: Duration) -> Result<Arc<Self>, String> {
        let store = build_store(&config)?;
        let signer = Arc::new(signer(&config)?);
        let indexer = indexer_with_retry(&config, Arc::clone(&store), retry)?;
        let running = Self::prepare(config, indexer, &signer)?;
        let running = Arc::new(Self::launch(running, true));
        Ok(Arc::new(Self {
            store,
            signer,
            running: RwLock::new(running),
            reloading: tokio::sync::Mutex::new(()),
            retry,
        }))
    }

    /// Builds everything a configuration needs. Nothing runs yet.
    fn prepare(
        config: Config,
        indexer: Arc<Indexer>,
        signer: &Arc<Signer>,
    ) -> Result<(Running, Arc<server::AppState>), String> {
        let state = Arc::new(
            server::AppState::new(&config, Arc::clone(&indexer), Arc::clone(signer))
                .map_err(|e| e.to_string())?,
        );
        let router = server::router(
            Arc::clone(&state),
            config.webhook.as_ref().map(|w| w.path.as_str()),
        );
        Ok((
            Running {
                digest: digest(&config),
                sources: sources_digest(&config),
                config,
                indexer,
                router,
                tasks: Vec::new(),
            },
            state,
        ))
    }

    fn launch((mut running, state): (Running, Arc<server::AppState>), refresh: bool) -> Running {
        let indexer = Arc::clone(&running.indexer);
        running.tasks = vec![
            tokio::spawn(indexer.run(refresh)).abort_handle(),
            tokio::spawn(server::housekeeping(state)).abort_handle(),
        ];
        running
    }

    fn current(&self) -> Arc<Running> {
        Arc::clone(&self.running.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Files whose changes have to be noticed.
    pub fn files(&self) -> BTreeSet<PathBuf> {
        self.current().config.files()
    }

    /// Replaces the configuration. On an error the running one stays in use.
    pub async fn reload(&self, config: Config) -> Result<Reload, String> {
        let _one_at_a_time = self.reloading.lock().await;
        let old = self.current();
        if digest(&config) == old.digest {
            return Ok(Reload::Unchanged);
        }
        let fixed = |c: &Config| {
            format!(
                "{:?} {:?} {:?} {:?} {}",
                c.server.listen,
                c.server.tls,
                c.server.signing_key_file,
                c.cache.dir,
                c.cache.persist
            )
        };
        if fixed(&config) != fixed(&old.config) {
            return Err(t!("reload-needs-restart"));
        }
        // Only a change to the sources is a reason to read them, or a read
        // that is still running and ends together with the old configuration.
        let same_sources = sources_digest(&config) == old.sources && old.indexer.settled();
        let indexer = indexer_with_retry(&config, Arc::clone(&self.store), self.retry)?;
        indexer.inherit(&old.indexer, same_sources).await;
        let prepared = Self::prepare(config, indexer, &self.signer)?;
        let running = Arc::new(Self::launch(prepared, !same_sources));
        *self.running.write().unwrap_or_else(PoisonError::into_inner) = running;
        Ok(Reload::Applied)
    }

    /// Names of all packages in the index.
    pub async fn packages(&self) -> Vec<String> {
        let catalog = self.current().indexer.catalog().await;
        let names = catalog.entries.iter().map(|e| e.meta.package.clone());
        names.collect()
    }

    /// Reads the sources now.
    pub fn refresh(&self) {
        self.current().indexer.trigger();
    }

    /// Reads everything at once and reports `request` as done. If the settings
    /// change in between, the new sources are read as well.
    pub async fn refresh_now(&self, request: &str) {
        loop {
            let running = self.current();
            running.indexer.refresh_now(request).await;
            if Arc::ptr_eq(&running, &self.current()) {
                return;
            }
        }
    }

    pub fn router(self: &Arc<Self>) -> Router {
        async fn forward(State(app): State<Arc<App>>, request: Request) -> Response {
            let router = app.current().router.clone();
            match router.oneshot(request).await {
                Ok(response) => response,
                Err(never) => match never {},
            }
        }
        Router::new().fallback(forward).with_state(Arc::clone(self))
    }
}

/// Builds the HTTP application and starts the background work. Must run
/// inside a Tokio runtime.
pub fn start(config: &Config) -> Result<Router, String> {
    Ok(App::new(config.clone())?.router())
}
