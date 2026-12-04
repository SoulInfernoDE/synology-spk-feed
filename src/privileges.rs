//! Started as root (the default in container managers that cannot set a user),
//! spkfeed makes its data folder its own and then gives up root for good.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use rustix::process::{Gid, Uid};

use crate::t;

/// The user and group spkfeed runs as.
pub const ID: u32 = 65532;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not started as root: nothing to do.
    NotRoot,
    /// Root was given up. `group` is a group of the host that spkfeed keeps,
    /// because the folder's DSM access list lets in that group only.
    Dropped { group: Option<u32> },
}

/// Must run before any other thread exists, because Linux changes the user of
/// the calling thread only.
pub fn drop_root(data_dir: Option<&Path>) -> Result<Outcome, String> {
    if !rustix::process::geteuid().is_root() {
        return Ok(Outcome::NotRoot);
    }
    if threads() != Some(1) {
        return Err(t!("privileges-threads"));
    }
    let mut groups = Vec::new();
    if let Some(dir) = data_dir {
        own(dir).map_err(|e| t!("privileges-folder", path = dir.display(), error = e))?;
        // Some DSM versions keep the access list of a folder made in File Station
        // although it now belongs to spkfeed. Then a group that the list lets in
        // is used, so that nobody has to change permissions by hand.
        if !usable(dir, &[]) {
            match acl_group(dir).filter(|gid| usable(dir, &[Gid::from_raw(*gid)])) {
                Some(gid) => groups.push(Gid::from_raw(gid)),
                None => return Err(t!("privileges-acl", path = dir.display())),
            }
        }
    }
    // The checks above ran in threads of their own; they have ended.
    if !(0..50).any(|_| {
        threads() == Some(1) || {
            std::thread::sleep(std::time::Duration::from_millis(2));
            false
        }
    }) {
        return Err(t!("privileges-threads"));
    }
    let (uid, gid) = (Uid::from_raw(ID), Gid::from_raw(ID));
    rustix::thread::set_thread_groups(&groups)
        .and_then(|()| rustix::thread::set_thread_res_gid(gid, gid, gid))
        .and_then(|()| rustix::thread::set_thread_res_uid(uid, uid, uid))
        .map_err(|e| t!("privileges-failed", error = e))?;
    // Root must not be reachable again.
    if rustix::process::getuid() != uid
        || rustix::process::geteuid() != uid
        || rustix::thread::set_thread_uid(Uid::ROOT).is_ok()
    {
        return Err(t!("privileges-failed", error = "uid"));
    }
    Ok(Outcome::Dropped {
        group: groups.first().map(|g| g.as_raw()),
    })
}

/// Whether spkfeed, as user 65532 with these extra groups, may read, write and
/// enter `dir`. Asks the kernel from a thread that takes on that identity, so
/// the access list of DSM is taken into account and nothing is written.
fn usable(dir: &Path, groups: &[Gid]) -> bool {
    let (uid, gid) = (Uid::from_raw(ID), Gid::from_raw(ID));
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                rustix::thread::set_thread_groups(groups)
                    .and_then(|()| rustix::thread::set_thread_res_gid(gid, gid, gid))
                    .and_then(|()| rustix::thread::set_thread_res_uid(uid, uid, uid))
                    .and_then(|()| {
                        rustix::fs::access(
                            dir,
                            rustix::fs::Access::READ_OK
                                | rustix::fs::Access::WRITE_OK
                                | rustix::fs::Access::EXEC_OK,
                        )
                    })
                    .is_ok()
            })
            .join()
            .unwrap_or(false)
    })
}

/// A group of the host that the DSM access list of `dir` lets read and write.
fn acl_group(dir: &Path) -> Option<u32> {
    let mut lists = Vec::new();
    for name in ["system.syno_acl_self", "system.syno_acl_inherit"] {
        let mut buffer = [0u8; 4096];
        if let Ok(length) = rustix::fs::getxattr(dir, name, &mut buffer[..]) {
            lists.push(buffer[..length].to_vec());
        }
    }
    writable_group(&lists)
}

// One DSM access list: a version, then entries of five numbers each: kind,
// permissions, inheritance, user or group id, level.
const ACL_DENY: u32 = 0x1;
const ACL_ALLOW: u32 = 0x2;
const ACL_GROUP: u32 = 0x8;
const ACL_EVERYONE: u32 = 0x10;
const ACL_OWNER: u32 = 0x20;
/// Read, write, execute, create folders, delete and the attributes: what
/// File Station calls "Read/Write".
const ACL_READ_WRITE: u32 = 0x37cf;

/// The first group that the lists allow to read and write, unless an entry
/// denies it, everyone or the owner (spkfeed) any of that.
pub(crate) fn writable_group(lists: &[Vec<u8>]) -> Option<u32> {
    let entries: Vec<[u32; 5]> = lists
        .iter()
        .filter(|list| list.len() >= 4 && (list.len() - 4) % 20 == 0)
        .flat_map(|list| {
            list[4..].as_chunks::<20>().0.iter().map(|entry| {
                let mut numbers = [0u32; 5];
                for (n, bytes) in numbers.iter_mut().zip(entry.as_chunks::<4>().0) {
                    *n = u32::from_le_bytes(*bytes);
                }
                numbers
            })
        })
        .collect();
    let denied = |group: Option<u32>| {
        entries.iter().any(|&[kind, permissions, _, id, _]| {
            kind & ACL_DENY != 0
                && permissions & ACL_READ_WRITE != 0
                && (kind & (ACL_EVERYONE | ACL_OWNER) != 0
                    || (kind & ACL_GROUP != 0 && Some(id) == group))
        })
    };
    entries
        .iter()
        .find(|&&[kind, permissions, _, id, _]| {
            kind & ACL_ALLOW != 0
                && kind & ACL_GROUP != 0
                && permissions & ACL_READ_WRITE == ACL_READ_WRITE
                && id != 0
                && !denied(Some(id))
        })
        .map(|entry| entry[3])
}

fn threads() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("Threads:"))
        .and_then(|n| n.trim().parse().ok())
}

/// Hands the folder and what is in it to spkfeed, readable only by it. Writes
/// nothing if that is already so. Links are not followed and other mounts are
/// left alone.
fn own(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other(t!("privileges-not-folder")));
    }
    let taken_over = meta.uid() != ID || meta.gid() != ID;
    if taken_over {
        let device = meta.dev();
        let mut pending: Vec<PathBuf> = vec![dir.to_owned()];
        while let Some(path) = pending.pop() {
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.dev() != device {
                continue;
            }
            if meta.uid() != ID || meta.gid() != ID {
                std::os::unix::fs::lchown(&path, Some(ID), Some(ID))?;
            }
            if meta.is_dir() {
                for entry in std::fs::read_dir(&path)? {
                    pending.push(entry?.path());
                }
            }
        }
    }
    // Also replaces the ACL that DSM puts on folders made in File Station. A
    // folder that already was spkfeed's is left as it is unless others may write.
    let mode = meta.permissions().mode() & 0o7777;
    if (taken_over && mode != 0o700) || mode & 0o022 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_process_is_not_root_and_has_threads() {
        // The tests do not run as root, so dropping does nothing; the check
        // for other threads is what protects a real start.
        if !rustix::process::geteuid().is_root() {
            assert_eq!(drop_root(None).unwrap(), Outcome::NotRoot);
        }
        assert!(threads().is_some());
    }

    fn list(entries: &[[u32; 5]]) -> Vec<u8> {
        let mut bytes = 1u32.to_le_bytes().to_vec();
        for entry in entries {
            for n in entry {
                bytes.extend(n.to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn picks_a_group_the_acl_lets_read_and_write() {
        // Taken from DSM 7.4: the access list of a share like the user's.
        let administrators = [0x0a, 0x37cf, 6, 101, 1];
        let http_read = [0x0a, 0x1c5, 6, 1023, 1];
        let user_deny = [0x05, 0x7fcf, 6, 1026, 1];
        assert_eq!(
            writable_group(&[list(&[user_deny, http_read, administrators])]),
            Some(101)
        );
        assert_eq!(writable_group(&[list(&[http_read])]), None, "read only");
        let deny_admins = [0x09, 0x7fcf, 6, 101, 0];
        assert_eq!(
            writable_group(&[list(&[deny_admins]), list(&[administrators])]),
            None,
            "a denying entry in another list counts too"
        );
        let deny_everyone = [0x11, 0x2, 6, u32::MAX, 0];
        assert_eq!(
            writable_group(&[list(&[deny_everyone, administrators])]),
            None
        );
        let root_group = [0x0a, 0x37cf, 6, 0, 1];
        assert_eq!(writable_group(&[list(&[root_group])]), None, "never root");
        let mut broken = list(&[administrators]);
        broken.extend([0, 0, 0]);
        assert_eq!(
            writable_group(&[broken]),
            None,
            "a list that does not fit is ignored"
        );
        let user_allow = [0x06, 0x37cf, 6, 1026, 1];
        assert_eq!(
            writable_group(&[list(&[user_allow])]),
            None,
            "a user is no group"
        );
        let deny_ownership = [0x09, 0x4800, 6, 101, 0];
        assert_eq!(
            writable_group(&[list(&[deny_ownership, administrators])]),
            Some(101),
            "denying other rights does not matter"
        );
        assert_eq!(writable_group(&[]), None);
    }
}
