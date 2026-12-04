//! Writes a feed as static files for hosts that cannot run spkfeed (GitHub
//! Pages, Codeberg Pages, any web space). A static file cannot see which
//! device asks, so only `noarch` packages for DSM 7 are exported, in the
//! newest version and with English texts.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;

use crate::arch;
use crate::catalog::{Entry, Indexer};
use crate::config::Config;
use crate::feed::{self, Device, Links};
use crate::source::{Fetch, encode};
use crate::t;
use crate::version::cmp_versions;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("{0}")]
    Message(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Source(#[from] crate::source::SourceError),
    #[error("{0}")]
    Http(#[from] reqwest::Error),
}

pub async fn run(
    config: &Config,
    indexer: &Indexer,
    feed_id: &str,
    out: &Path,
    base_url: &str,
    beta: bool,
) -> Result<(), ExportError> {
    let feed = config
        .feeds
        .iter()
        .find(|f| f.id == feed_id)
        .ok_or_else(|| ExportError::Message(t!("export-unknown-feed", feed = feed_id)))?;
    let wanted_sources: Option<Vec<usize>> = (!feed.sources.is_empty()).then(|| {
        feed.sources
            .iter()
            .filter_map(|id| indexer.sources.iter().position(|s| &s.id == id))
            .collect()
    });
    let base = base_url.trim_end_matches('/');
    let catalog = indexer.catalog().await;

    let mut newest: BTreeMap<&str, &Arc<Entry>> = BTreeMap::new();
    let mut skipped = 0usize;
    for entry in &catalog.entries {
        if wanted_sources
            .as_ref()
            .is_some_and(|s| !s.contains(&entry.source))
            || (entry.beta && !beta)
        {
            continue;
        }
        let dsm7 = entry.meta.os_min.is_some_and(|m| m.major >= 7);
        if !arch::is_noarch(&entry.meta.archs) || !dsm7 {
            skipped += 1;
            continue;
        }
        let name = entry.meta.package.as_str();
        if newest
            .get(name)
            .is_none_or(|current| cmp_versions(&entry.meta.version, &current.meta.version).is_gt())
        {
            newest.insert(name, entry);
        }
    }
    if skipped > 0 {
        tracing::warn!("{}", t!("export-skipped", count = skipped));
    }

    tokio::fs::create_dir_all(out.join("spk")).await?;
    tokio::fs::create_dir_all(out.join("icons")).await?;
    let device = Device {
        platform: "noarch".into(),
        build: u32::MAX,
        major: 7,
        language: "enu".into(),
        unique: None,
        beta,
    };
    let mut packages = Vec::new();
    for entry in newest.values() {
        let file = format!("{}-{}", entry.asset, sanitize(&entry.artifact.file_name));
        copy_spk(indexer, entry, &out.join("spk").join(&file)).await?;
        let mut icons = Vec::new();
        for id in [&entry.meta.icon_72_id, &entry.meta.icon_256_id]
            .into_iter()
            .flatten()
        {
            let png = indexer.store.icon(id).unwrap_or_default();
            tokio::fs::write(out.join("icons").join(format!("{id}.png")), png).await?;
            icons.push(format!("{base}/icons/{id}.png"));
        }
        let links = Links {
            download: format!("{base}/spk/{}", encode(&file)),
            icon_retina: entry
                .meta
                .icon_256_id
                .as_ref()
                .map(|id| format!("{base}/icons/{id}.png")),
            icons,
        };
        packages.push(feed::render_entry(entry, &device, links));
    }
    let json = serde_json::to_vec_pretty(&serde_json::json!({ "packages": packages }))
        .map_err(|e| ExportError::Message(e.to_string()))?;
    crate::catalog::write_atomic(&out.join("packages.json"), &json)?;
    println!(
        "{}",
        t!("export-done", count = packages.len(), path = out.display())
    );
    Ok(())
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-+".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

async fn copy_spk(indexer: &Indexer, entry: &Entry, target: &Path) -> Result<(), ExportError> {
    match &entry.artifact.fetch {
        Fetch::File(path) => {
            tokio::fs::copy(path, target).await?;
        }
        Fetch::Http(url) => {
            let response = indexer.sources[entry.source].open_http(url).await?;
            let mut file = tokio::fs::File::create(target).await?;
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                file.write_all(&chunk?).await?;
            }
            file.flush().await?;
        }
    }
    Ok(())
}
