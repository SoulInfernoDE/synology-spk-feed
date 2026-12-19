//! Keeps the index of all SPKs. Each new file is downloaded once, hashed and
//! parsed; the result stays in memory and, unless switched off, on disk for restarts.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Bytes;
use futures_util::StreamExt;
use md5::{Digest as _, Md5};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::sync::{Notify, RwLock, Semaphore};

use crate::source::{Artifact, Fetch, Source, SourceError};
use crate::spk::{self, SpkMeta};
use crate::t;
use crate::watch::Watch;

/// A file that cannot be read is tried again after a minute, then ever more
/// rarely, so a broken package does not keep the server behind it busy.
const RETRY_FIRST: Duration = Duration::from_secs(60);
const RETRY_LAST: Duration = Duration::from_secs(24 * 3600);
/// Longest pause before a source that could not be read is tried again.
const SOURCE_RETRY_LAST: Duration = Duration::from_secs(3600);

#[derive(Debug)]
pub struct Entry {
    /// URL-safe identifier used in download links.
    pub asset: String,
    pub source: usize,
    pub artifact: Artifact,
    pub meta: SpkMeta,
    pub md5: String,
    pub sha256: String,
    pub size: u64,
    pub beta: bool,
}

#[derive(Default)]
pub struct Catalog {
    pub entries: Vec<Arc<Entry>>,
    by_asset: HashMap<String, Arc<Entry>>,
    pub refreshed: Option<SystemTime>,
}

impl Catalog {
    fn new(entries: Vec<Arc<Entry>>) -> Self {
        let by_asset = entries
            .iter()
            .map(|e| (e.asset.clone(), Arc::clone(e)))
            .collect();
        Self {
            entries,
            by_asset,
            refreshed: Some(SystemTime::now()),
        }
    }

    pub fn get(&self, asset: &str) -> Option<&Arc<Entry>> {
        self.by_asset.get(asset)
    }

    pub fn has_icon(&self, id: &str) -> bool {
        self.entries.iter().any(|e| {
            e.meta.icon_72_id.as_deref() == Some(id) || e.meta.icon_256_id.as_deref() == Some(id)
        })
    }
}

/// What is known about one file revision.
#[derive(Clone, Serialize, Deserialize)]
struct CachedMeta {
    meta: SpkMeta,
    md5: String,
    sha256: String,
    size: u64,
}

#[derive(Debug, thiserror::Error)]
enum IndexError {
    #[error("{0}")]
    Source(#[from] SourceError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Spk(#[from] spk::SpkError),
    #[error("{0}")]
    Size(String),
}

/// Everything learned about packages, kept in memory. The disk copy is read
/// once per file revision after a start and written only for new revisions.
/// It survives a reload of the configuration.
pub struct Store {
    dir: Option<PathBuf>,
    known: Mutex<HashMap<String, Arc<CachedMeta>>>,
    icons: Mutex<HashMap<String, Bytes>>,
    failed: Mutex<HashMap<String, (Instant, Duration)>>,
}

impl Store {
    /// With `dir` set to `None` nothing is ever written to disk.
    pub fn new(dir: Option<PathBuf>) -> std::io::Result<Self> {
        if let Some(dir) = &dir {
            for sub in ["meta", "icons"] {
                std::fs::create_dir_all(dir.join(sub))?;
            }
            // Versions before 0.2 downloaded packages to this folder.
            let _ = std::fs::remove_dir_all(dir.join("tmp"));
        }
        Ok(Self {
            dir,
            known: Mutex::default(),
            icons: Mutex::default(),
            failed: Mutex::default(),
        })
    }

    fn path(&self, sub: &str, name: String) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(sub).join(name))
    }

    fn get(&self, asset: &str) -> Option<Arc<CachedMeta>> {
        if let Some(found) = lock(&self.known).get(asset) {
            return Some(Arc::clone(found));
        }
        let bytes = std::fs::read(self.path("meta", format!("{asset}.json"))?).ok()?;
        let cached: Arc<CachedMeta> = Arc::new(serde_json::from_slice(&bytes).ok()?);
        for id in icon_ids(&cached.meta) {
            let png = std::fs::read(self.path("icons", format!("{id}.png"))?).ok()?;
            lock(&self.icons).insert(id, Bytes::from(png));
        }
        lock(&self.known).insert(asset.to_owned(), Arc::clone(&cached));
        Some(cached)
    }

    fn put(&self, asset: &str, cached: CachedMeta) -> std::io::Result<Arc<CachedMeta>> {
        if let Some(path) = self.path("meta", format!("{asset}.json")) {
            write_atomic(
                &path,
                &serde_json::to_vec(&cached).map_err(std::io::Error::other)?,
            )?;
        }
        let cached = Arc::new(cached);
        lock(&self.known).insert(asset.to_owned(), Arc::clone(&cached));
        Ok(cached)
    }

    fn put_icon(&self, png: Vec<u8>) -> std::io::Result<String> {
        let id = hex::encode(Sha256::digest(&png));
        if lock(&self.icons).contains_key(&id) {
            return Ok(id);
        }
        if let Some(path) = self.path("icons", format!("{id}.png")) {
            write_atomic(&path, &png)?;
        }
        lock(&self.icons).insert(id.clone(), Bytes::from(png));
        Ok(id)
    }

    pub fn icon(&self, id: &str) -> Option<Bytes> {
        lock(&self.icons).get(id).cloned()
    }

    fn failed_recently(&self, asset: &str) -> bool {
        lock(&self.failed)
            .get(asset)
            .is_some_and(|(when, pause)| when.elapsed() < *pause)
    }

    /// Returns true for the first failure of a file.
    fn note_failure(&self, asset: &str) -> bool {
        let mut failed = lock(&self.failed);
        let pause = failed
            .get(asset)
            .map(|(_, pause)| (*pause * 4).min(RETRY_LAST));
        failed.insert(
            asset.to_owned(),
            (Instant::now(), pause.unwrap_or(RETRY_FIRST)),
        );
        pause.is_none()
    }

    /// Forgets everything outside `seen` (asset and icon ids still in use).
    fn prune(&self, seen: &BTreeSet<String>) {
        lock(&self.known).retain(|id, _| seen.contains(id));
        lock(&self.icons).retain(|id, _| seen.contains(id));
        lock(&self.failed).retain(|id, _| seen.contains(id));
        let Some(dir) = &self.dir else { return };
        for (sub, extension) in [("meta", ".json"), ("icons", ".png")] {
            let Ok(list) = std::fs::read_dir(dir.join(sub)) else {
                continue;
            };
            for entry in list.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let keep = name
                    .strip_suffix(extension)
                    .is_some_and(|id| seen.contains(id));
                if !keep {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// When the sources are read. Everything is optional: without any of these,
/// only the start and webhooks read them.
#[derive(Clone, Debug, Default)]
pub struct Schedule {
    pub interval: Option<Duration>,
    /// Extra looks after a webhook, for files attached after the announcement.
    pub recheck: Vec<Duration>,
    /// A request that finds an older index has it refreshed first.
    pub max_age: Option<Duration>,
    /// First pause before a source that could not be read is tried again.
    /// It doubles with every failure, up to `SOURCE_RETRY_LAST`.
    pub retry: Option<Duration>,
}

struct Progress {
    last_attempt: Option<Instant>,
    failing: BTreeSet<String>,
    seen: BTreeSet<String>,
}

pub struct Indexer {
    pub sources: Vec<Arc<Source>>,
    pub store: Arc<Store>,
    schedule: Schedule,
    max_spk_bytes: u64,
    catalog: RwLock<Arc<Catalog>>,
    wake: Notify,
    /// Wakes the refresh loop after a source could not be read.
    failed: Notify,
    /// Number of reads that are running, and whether all sources were read once.
    reading: AtomicUsize,
    read_once: AtomicBool,
    progress: tokio::sync::Mutex<Progress>,
    last_attempt: Mutex<Option<Instant>>,
    downloads: Semaphore,
    /// One flag per source: false while a watched folder has not changed.
    dirty: Vec<Arc<AtomicBool>>,
    watches: Vec<Option<Watch>>,
    /// What the package's web interface shows, written only when it changes.
    status: Mutex<Option<StatusFile>>,
    /// Why a source could not be read, by source id.
    errors: Mutex<BTreeMap<String, String>>,
    /// Package versions the source lists but the settings leave out.
    left_out: Mutex<BTreeSet<(String, String)>>,
}

struct StatusFile {
    path: PathBuf,
    written: String,
    /// What is in the file, and the last refresh asked for that is done.
    body: serde_json::Value,
    answered: Option<String>,
}

impl StatusFile {
    fn write(&mut self) -> bool {
        self.body["answered"] = serde_json::json!(self.answered);
        match write_atomic(&self.path, self.body.to_string().as_bytes()) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    "{}",
                    t!(
                        "status-write-failed",
                        path = self.path.display(),
                        error = error
                    )
                );
                false
            }
        }
    }
}

impl Indexer {
    pub fn new(
        sources: Vec<Source>,
        store: Arc<Store>,
        schedule: Schedule,
        max_spk_bytes: u64,
    ) -> Arc<Self> {
        Arc::new_cyclic(|weak: &std::sync::Weak<Self>| {
            let mut dirty = Vec::new();
            let mut watches = Vec::new();
            for source in &sources {
                let flag = Arc::new(AtomicBool::new(true));
                let watch = source.directory().and_then(|path| {
                    let (flag, weak) = (Arc::clone(&flag), weak.clone());
                    let result = crate::watch::tree(path, move || {
                        flag.store(true, Ordering::SeqCst);
                        if let Some(indexer) = weak.upgrade() {
                            indexer.wake.notify_one();
                        }
                    });
                    result
                        .inspect_err(|error| {
                            tracing::warn!(
                                "{}",
                                t!("watch-failed", path = path.display(), error = error)
                            );
                        })
                        .ok()
                });
                dirty.push(flag);
                watches.push(watch);
            }
            Self {
                sources: sources.into_iter().map(Arc::new).collect(),
                store,
                schedule,
                max_spk_bytes,
                catalog: RwLock::new(Arc::new(Catalog::default())),
                wake: Notify::new(),
                failed: Notify::new(),
                reading: AtomicUsize::new(0),
                read_once: AtomicBool::new(false),
                progress: tokio::sync::Mutex::new(Progress {
                    last_attempt: None,
                    failing: BTreeSet::new(),
                    seen: BTreeSet::new(),
                }),
                last_attempt: Mutex::new(None),
                downloads: Semaphore::new(2),
                dirty,
                watches,
                status: Mutex::new(None),
                errors: Mutex::new(BTreeMap::new()),
                left_out: Mutex::new(BTreeSet::new()),
            }
        })
    }

    /// Keeps a summary of the catalog in `path` for a user interface. It is
    /// rewritten only when its content changes, so a quiet index writes nothing.
    pub fn set_status_file(&self, path: PathBuf) {
        *lock(&self.status) = Some(StatusFile {
            path,
            written: String::new(),
            body: serde_json::Value::Null,
            answered: None,
        });
    }

    fn write_status(&self, entries: &[Arc<Entry>]) {
        let mut guard = lock(&self.status);
        let Some(file) = guard.as_mut() else {
            return;
        };
        let mut packages: Vec<serde_json::Value> = entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "package": e.meta.package,
                    "name": e.meta.field("displayname").unwrap_or(&e.meta.package),
                    "version": e.meta.version,
                    "archs": e.meta.archs,
                    "beta": e.beta,
                    "source": self.sources[e.source].id,
                })
            })
            .collect();
        packages.sort_by_key(|p| (p["package"].to_string(), p["version"].to_string()));
        let left_out: Vec<serde_json::Value> = lock(&self.left_out)
            .iter()
            .map(|(package, version)| serde_json::json!({"package": package, "version": version}))
            .collect();
        let sources: Vec<serde_json::Value> = self
            .sources
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "error": lock(&self.errors).get(&s.id),
                    "prereleases_left_out": s.skipped_prereleases(),
                })
            })
            .collect();
        let body = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "packages": packages,
            "left_out": left_out,
            "sources": sources,
        });
        let text = body.to_string();
        if text == file.written {
            return;
        }
        let mut stamped = body;
        stamped["changed"] = serde_json::json!(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs())
        );
        file.body = stamped;
        if file.write() {
            file.written = text;
        }
    }

    pub async fn catalog(&self) -> Arc<Catalog> {
        Arc::clone(&*self.catalog.read().await)
    }

    /// Takes over what the indexer before a reload offered, so that nothing
    /// disappears while a source is unreachable. With `same_sources`, what is
    /// known about them stays as well, because nothing reads them again now.
    pub async fn inherit(&self, old: &Indexer, same_sources: bool) {
        let before = old.catalog().await;
        let entries = before
            .entries
            .iter()
            .filter_map(|entry| {
                let from = &old.sources[entry.source];
                let index = self
                    .sources
                    .iter()
                    .position(|s| s.id == from.id && s.fingerprint == from.fingerprint)?;
                self.entry(
                    index,
                    entry.asset.clone(),
                    entry.artifact.clone(),
                    &CachedMeta {
                        meta: entry.meta.clone(),
                        md5: entry.md5.clone(),
                        sha256: entry.sha256.clone(),
                        size: entry.size,
                    },
                )
            })
            .collect();
        let mut catalog = Catalog::new(entries);
        catalog.refreshed = before.refreshed;
        *self.catalog.write().await = Arc::new(catalog);
        *lock(&self.last_attempt) = *lock(&old.last_attempt);
        if same_sources {
            lock(&self.errors).clone_from(&lock(&old.errors));
            lock(&self.left_out).clone_from(&lock(&old.left_out));
            for (source, from) in self.sources.iter().zip(&old.sources) {
                source.inherit(from);
            }
            let (failing, seen) = {
                let progress = old.progress.lock().await;
                (progress.failing.clone(), progress.seen.clone())
            };
            let mut progress = self.progress.lock().await;
            progress.failing = failing;
            progress.seen = seen;
            self.read_once.store(true, Ordering::SeqCst);
        }
    }

    /// Whether all sources were read and no read is running, which would be
    /// lost if another indexer took over now.
    pub fn settled(&self) -> bool {
        self.read_once.load(Ordering::SeqCst) && self.reading.load(Ordering::SeqCst) == 0
    }

    fn failing(&self) -> bool {
        !lock(&self.errors).is_empty()
    }

    /// Asks the refresh loop to run now (used by webhooks).
    pub fn trigger(&self) {
        self.wake.notify_one();
    }

    /// Waits for reasons to read the sources and does so. Sleeps otherwise.
    /// Sources that could not be read are tried again on their own, ever more
    /// rarely, for example when the NAS starts before its network is up.
    pub async fn run(self: Arc<Self>, now: bool) {
        if now {
            self.refresh().await;
        }
        let next_full = || self.schedule.interval.map(|i| Instant::now() + i);
        let first_retry = || {
            let pause = self.schedule.retry.filter(|_| self.failing())?;
            Some((Instant::now() + pause, pause))
        };
        let mut full = next_full();
        let mut retry = first_retry();
        let mut rechecks: VecDeque<Instant> = VecDeque::new();
        loop {
            let next = full
                .into_iter()
                .chain(rechecks.front().copied())
                .chain(retry.map(|(at, _)| at))
                .min();
            let timer = async {
                match next {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = timer => {
                    let now = Instant::now();
                    let mut due = full.is_some_and(|at| at <= now);
                    while rechecks.front().is_some_and(|at| *at <= now) {
                        rechecks.pop_front();
                        due = true;
                    }
                    if !due {
                        self.read(true).await;
                        retry = retry.filter(|_| self.failing()).map(|(_, pause)| {
                            let pause = (pause * 2).min(SOURCE_RETRY_LAST);
                            (Instant::now() + pause, pause)
                        });
                        continue;
                    }
                }
                () = self.failed.notified() => {
                    retry = retry.or_else(first_retry);
                    continue;
                }
                () = self.wake.notified() => {
                    let start = Instant::now();
                    // Several pushes in a row cause one refresh.
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    // Watched folders report every change themselves.
                    if self.sources.iter().any(|s| s.directory().is_none()) {
                        rechecks = self.schedule.recheck.iter().map(|d| start + *d).collect();
                        rechecks.make_contiguous().sort_unstable();
                    }
                }
            }
            self.refresh().await;
            full = next_full();
        }
    }

    /// Refreshes an index older than `max_age` before answering a request,
    /// waiting a few seconds at most. One refresh runs at a time, and a failed
    /// one is not repeated before `max_age` has passed again.
    pub async fn ensure_fresh(self: &Arc<Self>) {
        let Some(max_age) = self.schedule.max_age else {
            return;
        };
        {
            // Checked and claimed in one step, so that of many devices asking
            // at the same time only one causes a refresh.
            let mut last = lock(&self.last_attempt);
            if last.is_some_and(|at| at.elapsed() < max_age) {
                return;
            }
            *last = Some(Instant::now());
        }
        let this = Arc::clone(self);
        let task = tokio::spawn(async move { this.refresh().await });
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }

    /// Reads all sources.
    pub async fn refresh(&self) {
        self.read(false).await;
        self.read_once.store(true, Ordering::SeqCst);
    }

    /// Reads everything because someone asked for it: watched folders and
    /// files that failed lately as well. The status file then names the
    /// request, even when nothing has changed, so that whoever asked knows.
    pub async fn refresh_now(&self, request: &str) {
        for dirty in &self.dirty {
            dirty.store(true, Ordering::SeqCst);
        }
        lock(&self.store.failed).clear();
        self.refresh().await;
        if let Some(file) = lock(&self.status).as_mut() {
            file.answered = Some(request.to_owned());
            file.write();
        }
    }

    /// Reads all sources or, with `only_failed`, those that could not be read
    /// the last time.
    async fn read(&self, only_failed: bool) {
        self.reading.fetch_add(1, Ordering::SeqCst);
        self.read_sources(only_failed).await;
        self.reading.fetch_sub(1, Ordering::SeqCst);
        if self.failing() {
            self.failed.notify_one();
        }
    }

    async fn read_sources(&self, only_failed: bool) {
        let mut progress = self.progress.lock().await;
        let started = Instant::now();
        let mut first = false;
        if only_failed {
            // The age of the index counts for the other sources, so it stays.
            if !self.failing() {
                return;
            }
        } else {
            *lock(&self.last_attempt) = Some(started);
            first = progress.last_attempt.replace(started).is_none();
        }
        let previous = self.catalog().await;
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        let mut complete = true;
        for (index, source) in self.sources.iter().enumerate() {
            let skipped = only_failed && !lock(&self.errors).contains_key(&source.id);
            let listed = if skipped
                || (!self.dirty[index].swap(false, Ordering::SeqCst)
                    && self.watches[index].is_some())
            {
                None
            } else {
                Some(source.list().await)
            };
            match listed {
                Some(Ok(artifacts)) => {
                    lock(&self.errors).remove(&source.id);
                    if progress.failing.remove(&source.id) {
                        tracing::info!("{}", t!("index-source-recovered", source = source.id));
                    }
                    for artifact in artifacts {
                        let (asset, icons, entry) =
                            self.index_one(index, source, artifact, &previous).await;
                        seen.insert(asset);
                        seen.extend(icons);
                        entries.extend(entry);
                    }
                    continue;
                }
                Some(Err(error)) => {
                    complete = false;
                    lock(&self.errors).insert(source.id.clone(), error.to_string());
                    self.dirty[index].store(true, Ordering::SeqCst);
                    // Once, not on every attempt: the log is a file as well.
                    if progress.failing.insert(source.id.clone()) {
                        tracing::warn!(
                            "{}",
                            t!("index-source-failed", source = source.id, error = error)
                        );
                    }
                }
                None => seen.extend(progress.seen.iter().cloned()),
            }
            // Keep serving what this source offered before.
            for entry in previous.entries.iter().filter(|e| e.source == index) {
                seen.insert(entry.asset.clone());
                seen.extend(icon_ids(&entry.meta));
                entries.push(Arc::clone(entry));
            }
        }
        let same = previous.refreshed.is_some()
            && previous.entries.len() == entries.len()
            && previous
                .entries
                .iter()
                .zip(&entries)
                .all(|(a, b)| Arc::ptr_eq(a, b));
        if complete && (first || seen != progress.seen) {
            self.store.prune(&seen);
        }
        progress.seen = seen;
        self.write_status(&entries);
        if same {
            tracing::debug!("{}", t!("index-unchanged"));
            return;
        }
        let count = entries.len();
        *self.catalog.write().await = Arc::new(Catalog::new(entries));
        tracing::info!(
            "{}",
            t!(
                "index-refreshed",
                count = count,
                seconds = format!("{:.1}", started.elapsed().as_secs_f32())
            )
        );
    }

    async fn index_one(
        &self,
        index: usize,
        source: &Source,
        artifact: Artifact,
        previous: &Catalog,
    ) -> (String, Vec<String>, Option<Arc<Entry>>) {
        let asset = asset_id(&source.fingerprint, &artifact);
        if let Some(existing) = previous.get(&asset) {
            return (asset, icon_ids(&existing.meta), Some(Arc::clone(existing)));
        }
        if self.store.failed_recently(&asset) {
            return (asset, Vec::new(), None);
        }
        let cached = match self.store.get(&asset) {
            Some(cached) => Ok(cached),
            None if artifact.size.is_some_and(|s| s > self.max_spk_bytes) => {
                Err(IndexError::Size(t!("index-too-large")))
            }
            None => self.fetch_and_parse(source, &artifact, &asset).await,
        };
        match cached {
            Ok(cached) => {
                let icons = icon_ids(&cached.meta);
                let entry = self.entry(index, asset.clone(), artifact, &cached);
                (asset, icons, entry)
            }
            Err(error) => {
                if self.store.note_failure(&asset) {
                    tracing::warn!(
                        "{}",
                        t!("index-file-failed", file = artifact.id, error = error)
                    );
                }
                (asset, Vec::new(), None)
            }
        }
    }

    fn entry(
        &self,
        index: usize,
        asset: String,
        artifact: Artifact,
        cached: &CachedMeta,
    ) -> Option<Arc<Entry>> {
        let source = &self.sources[index];
        if !source.wants(&cached.meta.package, &cached.meta.version) {
            lock(&self.left_out).insert((cached.meta.package.clone(), cached.meta.version.clone()));
            return None;
        }
        let beta = source.beta
            || artifact.prerelease
            || cached.meta.flag("beta").unwrap_or(false)
            || cached.meta.field("report_url").is_some();
        Some(Arc::new(Entry {
            asset,
            source: index,
            artifact,
            meta: cached.meta.clone(),
            md5: cached.md5.clone(),
            sha256: cached.sha256.clone(),
            size: cached.size,
            beta,
        }))
    }

    /// Reads a package as a stream. No copy of it is written to disk.
    async fn fetch_and_parse(
        &self,
        source: &Source,
        artifact: &Artifact,
        asset: &str,
    ) -> Result<Arc<CachedMeta>, IndexError> {
        let _permit = self
            .downloads
            .acquire()
            .await
            .map_err(std::io::Error::other)?;
        let limit = self.max_spk_bytes;
        let (mut meta, sums, size) = match &artifact.fetch {
            Fetch::File(path) => {
                let path = path.clone();
                tokio::task::spawn_blocking(move || parse(std::fs::File::open(path)?, limit))
                    .await
                    .map_err(std::io::Error::other)??
            }
            Fetch::Http(url) => {
                let response = source.open_http(url).await?;
                let expected = response.content_length();
                if expected.is_some_and(|l| l > limit) {
                    return Err(IndexError::Size(t!("index-too-large")));
                }
                let (sender, receiver) = tokio::sync::mpsc::channel(8);
                let parser = tokio::task::spawn_blocking(move || {
                    parse(
                        ChannelReader {
                            receiver,
                            current: Bytes::new(),
                        },
                        limit,
                    )
                });
                let mut stream = response.bytes_stream();
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk.map_err(std::io::Error::other);
                    let failed = chunk.is_err();
                    // The parser gave up, or the transfer broke off.
                    if sender.send(chunk).await.is_err() || failed {
                        break;
                    }
                }
                drop(sender);
                parser.await.map_err(std::io::Error::other)??
            }
        };
        // Registries that state a SHA-256 have to deliver exactly that.
        if artifact.revision.len() == 64
            && artifact.revision.bytes().all(|b| b.is_ascii_hexdigit())
            && !artifact.revision.eq_ignore_ascii_case(&sums.sha256)
        {
            return Err(IndexError::Size(t!("index-wrong-hash")));
        }
        // An upload that is still running, or a transfer that was cut off.
        if artifact.size.is_some_and(|expected| expected != size) {
            return Err(IndexError::Size(t!("index-wrong-size")));
        }
        meta.icon_72_id = meta
            .icon_72
            .take()
            .map(|png| self.store.put_icon(png))
            .transpose()?;
        meta.icon_256_id = meta
            .icon_256
            .take()
            .map(|png| self.store.put_icon(png))
            .transpose()?;
        Ok(self.store.put(
            asset,
            CachedMeta {
                meta,
                md5: sums.md5,
                sha256: sums.sha256,
                size,
            },
        )?)
    }
}

struct ChannelReader {
    receiver: tokio::sync::mpsc::Receiver<std::io::Result<Bytes>>,
    current: Bytes,
}

impl Read for ChannelReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        while self.current.is_empty() {
            match self.receiver.blocking_recv() {
                Some(chunk) => self.current = chunk?,
                None => return Ok(0),
            }
        }
        let count = buffer.len().min(self.current.len());
        buffer[..count].copy_from_slice(&self.current.split_to(count));
        Ok(count)
    }
}

/// Counts and hashes everything read through it.
struct Hashing<R> {
    inner: R,
    md5: Md5,
    sha256: Sha256,
    size: u64,
    limit: u64,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.size += count as u64;
        if self.size > self.limit {
            return Err(std::io::Error::other(t!("index-too-large")));
        }
        self.md5.update(&buffer[..count]);
        self.sha256.update(&buffer[..count]);
        Ok(count)
    }
}

struct Sums {
    md5: String,
    sha256: String,
}

fn parse(reader: impl Read, limit: u64) -> Result<(SpkMeta, Sums, u64), IndexError> {
    let mut hashing = Hashing {
        inner: reader,
        md5: Md5::new(),
        sha256: Sha256::new(),
        size: 0,
        limit,
    };
    let meta = spk::read_spk(&mut hashing)?;
    // The archive can end before the file does; the checksum covers all of it.
    std::io::copy(&mut hashing, &mut std::io::sink())?;
    let sums = Sums {
        md5: hex::encode(hashing.md5.finalize()),
        sha256: hex::encode(hashing.sha256.finalize()),
    };
    Ok((meta, sums, hashing.size))
}

fn icon_ids(meta: &SpkMeta) -> Vec<String> {
    [meta.icon_72_id.clone(), meta.icon_256_id.clone()]
        .into_iter()
        .flatten()
        .collect()
}

/// Identifier of one artifact revision: 32 hex characters, safe in URLs and file names.
pub fn asset_id(fingerprint: &str, artifact: &Artifact) -> String {
    let mut hasher = Sha256::new();
    for part in [fingerprint, &artifact.id, &artifact.revision] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    hex::encode(&hasher.finalize()[..16])
}

/// Writes through a temporary file and a rename, so readers never see half a file.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
