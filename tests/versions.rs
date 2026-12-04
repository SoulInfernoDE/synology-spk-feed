//! Single versions that are left out never reach the catalog.

fn spk(version: &str) -> Vec<u8> {
    let info = format!(
        "package=\"AdvancedACME\"\nversion=\"{version}\"\narch=\"noarch\"\nos_min_ver=\"7.0-40000\"\n"
    );
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(info.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "INFO", info.as_bytes())
        .unwrap();
    builder.into_inner().unwrap()
}

async fn versions(dir: &std::path::Path, exclude: &str) -> Vec<String> {
    let config = spkfeed::config::Config::parse(&format!(
        r#"
        [cache]
        persist = false
        [[source]]
        id = "d"
        kind = "directory"
        path = "{}"
        exclude_versions = [{exclude}]
        [[feed]]
        id = "f"
        "#,
        dir.display()
    ))
    .unwrap();
    let store = spkfeed::build_store(&config).unwrap();
    let indexer = spkfeed::build_indexer(&config, store).unwrap();
    indexer.refresh().await;
    let mut found: Vec<String> = indexer
        .catalog()
        .await
        .entries
        .iter()
        .map(|e| e.meta.version.clone())
        .collect();
    found.sort();
    found
}

#[tokio::test]
async fn a_test_build_with_a_higher_number_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    for version in ["0.1.18-0001", "0.1.90-0001", "0.1.91-0001"] {
        std::fs::write(dir.path().join(format!("a-{version}.spk")), spk(version)).unwrap();
    }
    assert_eq!(
        versions(dir.path(), "").await,
        ["0.1.18-0001", "0.1.90-0001", "0.1.91-0001"],
        "without the list everything is offered"
    );
    assert_eq!(
        versions(
            dir.path(),
            r#""AdvancedACME=0.1.90", "AdvancedACME=0.1.91""#
        )
        .await,
        ["0.1.18-0001"]
    );
    for version in ["0.1.9-0001", "0.1.92-0001"] {
        std::fs::write(dir.path().join(format!("a-{version}.spk")), spk(version)).unwrap();
    }
    assert_eq!(
        versions(dir.path(), r#""AdvancedACME=0.1.9*""#).await,
        ["0.1.18-0001", "0.1.9-0001"],
        "a whole series of test builds, but not 0.1.9 itself"
    );
    assert!(
        spkfeed::config::Config::parse(
            "[[source]]\nid = \"d\"\nkind = \"directory\"\npath = \"/x\"\nexclude_versions = [\"AdvancedACME=0.1.*9\"]\n[[feed]]\nid = \"f\"\n"
        )
        .is_err(),
        "a star in the middle is refused, not ignored"
    );
    assert!(
        spkfeed::config::Config::parse(
            "[[source]]\nid = \"d\"\nkind = \"directory\"\npath = \"/x\"\nexclude_versions = [\"0.1.91\"]\n[[feed]]\nid = \"f\"\n"
        )
        .is_err(),
        "a version without its package is refused"
    );
}
