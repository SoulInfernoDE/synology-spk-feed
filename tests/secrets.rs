//! Where secrets may come from. Alone in its file, because the folders are a
//! setting of the whole process.

use spkfeed::config::{read_secret, set_secret_dirs};

#[test]
fn secrets_outside_their_folders_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let path = |name: &str| root.path().join(name);
    for dir in ["allowed", "allowed-not", "other"] {
        std::fs::create_dir(path(dir)).unwrap();
        std::fs::write(path(dir).join("x"), "value\n").unwrap();
    }
    set_secret_dirs(vec![path("allowed")]);
    assert_eq!(read_secret(&path("allowed/x")).unwrap(), "value");
    assert!(read_secret(&path("other/x")).is_err());
    assert!(
        read_secret(&path("allowed-not/x")).is_err(),
        "same beginning"
    );
    assert!(read_secret(&path("allowed/../other/x")).is_err());
    std::os::unix::fs::symlink(path("other/x"), path("allowed/link")).unwrap();
    assert!(
        read_secret(&path("allowed/link")).is_err(),
        "a link leading out"
    );
    std::fs::write(path("allowed/empty"), " \n").unwrap();
    assert!(read_secret(&path("allowed/empty")).is_err());
}
