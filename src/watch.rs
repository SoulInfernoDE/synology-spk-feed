//! Change notifications from the kernel (inotify). Nothing is polled: as long
//! as nothing changes, no file and no folder is touched.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use notify::{EventKindMask, RecommendedWatcher, RecursiveMode, Watcher as _};

/// Stops watching when dropped.
pub struct Watch {
    _inner: RecommendedWatcher,
}

type Wanted = Box<dyn Fn(&notify::Event) -> bool + Send>;

fn watcher(
    call: Arc<dyn Fn() + Send + Sync>,
    kinds: EventKindMask,
    wanted: Wanted,
) -> notify::Result<RecommendedWatcher> {
    RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| {
            let relevant = match &event {
                // Lost events could have been ours.
                Err(_) => true,
                Ok(e) if e.need_rescan() => true,
                Ok(e) => changes(&e.kind) && wanted(e),
            };
            if relevant {
                call();
            }
        },
        notify::Config::default().with_event_kinds(kinds),
    )
}

/// Only changes count. Reading a watched file must not wake us up again.
fn content() -> EventKindMask {
    (EventKindMask::CORE - EventKindMask::MODIFY_META) | EventKindMask::ACCESS_CLOSE
}

fn changes(kind: &notify::EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode, EventKind};
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    }
}

/// Watches single files. Their folders are watched too, because many editors
/// replace a file instead of writing to it.
pub fn files(
    paths: &BTreeSet<PathBuf>,
    call: impl Fn() + Send + Sync + 'static,
) -> notify::Result<Watch> {
    let names = paths.clone();
    // Other files in the same folder are none of our business. Names like
    // `..data` are how container platforms swap a whole folder.
    let wanted = move |path: &Path| {
        names.contains(path)
            || path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".."))
    };
    let mut inner = watcher(
        Arc::new(call),
        content(),
        Box::new(move |event: &notify::Event| event.paths.iter().any(|path| wanted(path))),
    )?;
    let folders: BTreeSet<&Path> = paths.iter().filter_map(|p| p.parent()).collect();
    for folder in folders {
        inner.watch(folder, RecursiveMode::NonRecursive)?;
    }
    for path in paths {
        // A file mounted on its own into a container has no folder that reports it.
        let _ = inner.watch(path, RecursiveMode::NonRecursive);
    }
    Ok(Watch { _inner: inner })
}

/// Watches a folder with everything below it, for packages only. The NAS keeps
/// its own files next to them, which are no reason to read the folder.
pub fn tree(root: &Path, call: impl Fn() + Send + Sync + 'static) -> notify::Result<Watch> {
    let base = root.to_owned();
    let mut inner = watcher(
        Arc::new(call),
        // Rights as well: a package can become readable.
        content() | EventKindMask::MODIFY_META,
        Box::new(move |event: &notify::Event| {
            event
                .paths
                .iter()
                .any(|path| package(&base, path, &event.kind))
        }),
    )?;
    inner.watch(root, RecursiveMode::Recursive)?;
    Ok(Watch { _inner: inner })
}

fn package(root: &Path, path: &Path, kind: &notify::EventKind) -> bool {
    use notify::event::{CreateKind, EventKind, ModifyKind, RemoveKind};
    if let Ok(inside) = path.strip_prefix(root)
        && inside
            .iter()
            .any(|part| crate::source::hidden(&part.to_string_lossy()))
    {
        return false;
    }
    if crate::source::is_spk(&path.to_string_lossy()) {
        return true;
    }
    match kind {
        EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder) => true,
        // A renamed folder takes its packages along. What is gone could have been one.
        EventKind::Modify(ModifyKind::Name(_)) => path.is_dir() || !path.exists(),
        _ => path == root,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn only_our_own_files_count() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "1").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let _watch = files(&BTreeSet::from([file.clone()]), move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        for i in 0..50 {
            std::fs::write(dir.path().join("other"), i.to_string()).unwrap();
            std::fs::read(&file).unwrap();
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "foreign changes and reading are ignored"
        );
        std::fs::write(dir.path().join("new"), "2").unwrap();
        std::fs::rename(dir.path().join("new"), &file).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let replaced = calls.swap(0, Ordering::SeqCst);
        assert!(replaced > 0, "a replaced file is noticed");
        std::fs::write(&file, "3").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            calls.load(Ordering::SeqCst) > 0,
            "and changes after that as well"
        );
    }

    #[test]
    fn only_packages_count_in_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for folder in ["@eaDir", "#recycle", "sub"] {
            std::fs::create_dir(at(folder)).unwrap();
        }
        std::fs::write(at("a.spk"), "1").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let _watch = tree(dir.path(), move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let count = || {
            std::thread::sleep(Duration::from_millis(250));
            calls.swap(0, Ordering::SeqCst)
        };
        for i in 0..20 {
            for name in [
                "@eaDir/a.spk",
                "#recycle/a.spk",
                ".a.spk",
                "notes.txt",
                "sub/b.tmp",
            ] {
                std::fs::write(at(name), i.to_string()).unwrap();
            }
            std::fs::read(at("a.spk")).unwrap();
            std::fs::read_dir(dir.path()).unwrap().count();
        }
        std::fs::create_dir(at("@eaDir/x")).unwrap();
        assert_eq!(count(), 0, "nothing of this is a package");
        std::fs::write(at("sub/new.spk"), "1").unwrap();
        assert!(count() > 0, "a new package");
        std::fs::rename(at(".a.spk"), at("done.spk")).unwrap();
        assert!(count() > 0, "an upload that was completed");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(at("a.spk"), std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(count() > 0, "changed rights");
        std::fs::rename(at("sub"), at("renamed")).unwrap();
        assert!(count() > 0, "a renamed folder");
        std::fs::write(at("renamed/later.spk"), "1").unwrap();
        assert!(count() > 0, "a package in the renamed folder");
        std::fs::rename(at("renamed"), at("#recycle/renamed")).unwrap();
        assert!(count() > 0, "a deleted folder");
        std::fs::remove_file(at("a.spk")).unwrap();
        assert!(count() > 0, "a deleted package");
    }
}
