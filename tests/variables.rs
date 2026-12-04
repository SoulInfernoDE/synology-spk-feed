//! Setup from `SPKFEED_*` variables, the way Container Manager starts a
//! container. Alone in its file, because the folders for secrets are a setting
//! of the whole process.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Command;

use spkfeed::config::{BetaPolicy, SourceKind, set_secret_dirs};
use spkfeed::setup::{SECRETS, from_env};

fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let map: BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |name| map.get(name).cloned()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn variables_make_a_configuration_and_secrets_stay_in_the_data_folder() {
    let data = tempfile::tempdir().unwrap();
    let secrets = data.path().join(SECRETS);
    set_secret_dirs(vec![secrets.clone()]);
    let base = [
        ("SPKFEED_SOURCE_URL", "http://forgejo:3000"),
        ("SPKFEED_REPOS", "me/one, me/two  other/*"),
        ("SPKFEED_PRERELEASES", "yes"),
        ("SPKFEED_BETA", "always"),
        ("SPKFEED_PUBLIC_URL", "https://pkg.example.com/"),
        // Placeholders and defaults of the image count as not given.
        ("SPKFEED_OWNER", "-"),
        ("SPKFEED_PRIVATE", "true"),
        (
            "SPKFEED_EXCLUDE_VERSIONS",
            "AdvancedACME=0.1.90 AdvancedACME=0.1.91",
        ),
    ];
    let with_token = |token: &str| {
        let mut all = base.to_vec();
        all.push(("SPKFEED_TOKEN", token));
        vars(&all)
    };

    // Without writing, nothing is created.
    let dry = from_env(&with_token("first"), data.path(), false).unwrap();
    assert!(!secrets.exists());
    assert!(dry.feed_address.is_none());

    let first = from_env(&with_token("first"), data.path(), true).unwrap();
    let config = &first.config;
    assert_eq!(config.cache.dir, data.path());
    let SourceKind::ForgejoReleases {
        base_url,
        repos,
        prereleases,
        token_file,
        ..
    } = &config.sources[0].kind
    else {
        panic!("wrong kind");
    };
    assert_eq!(base_url, "http://forgejo:3000");
    assert_eq!(
        config.sources[0]
            .exclude_versions
            .iter()
            .collect::<Vec<_>>(),
        ["AdvancedACME=0.1.90", "AdvancedACME=0.1.91"]
    );
    assert_eq!(repos, &["me/one", "me/two", "other/*"]);
    assert!(prereleases);
    let token_file = token_file.clone().unwrap();
    assert_eq!(std::fs::read_to_string(&token_file).unwrap(), "first\n");
    assert_eq!(mode(&token_file), 0o600);
    assert_eq!(mode(&secrets), 0o700);
    let feed = &config.feeds[0];
    assert_eq!(feed.path, "/private");
    assert_eq!(feed.beta, BetaPolicy::Always);
    let secret_file = feed.secret_file.clone().unwrap();
    assert_eq!(mode(&secret_file), 0o600);
    let address = first.feed_address.clone().unwrap();
    assert!(
        address.starts_with("https://pkg.example.com/private/"),
        "{address}"
    );
    assert_eq!(first.notes.len(), 2, "stored, feed created");
    assert_eq!(first.warnings.len(), 1, "take the variable out");

    // The next start: same feed address, nothing written.
    let before = std::fs::metadata(&token_file).unwrap().modified().unwrap();
    let again = from_env(&with_token("first"), data.path(), true).unwrap();
    assert_eq!(again.feed_address.as_ref(), Some(&address));
    assert!(again.notes.is_empty());
    assert_eq!(again.warnings.len(), 1, "as long as the variable is set");
    assert_eq!(
        std::fs::metadata(&token_file).unwrap().modified().unwrap(),
        before
    );

    // A new token in the variable replaces the stored one.
    from_env(&with_token("second"), data.path(), true).unwrap();
    assert_eq!(std::fs::read_to_string(&token_file).unwrap(), "second\n");

    // Variable removed: the stored token stays in use.
    let removed = from_env(&vars(&base), data.path(), true).unwrap();
    let SourceKind::ForgejoReleases { token_file, .. } = &removed.config.sources[0].kind else {
        panic!("wrong kind");
    };
    assert!(token_file.is_some());
    assert!(removed.notes.is_empty());
    assert!(removed.warnings.is_empty(), "nothing to ask for any more");
    assert_eq!(removed.feed_address.as_ref(), Some(&address));
    let leftovers: Vec<_> = std::fs::read_dir(&secrets)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(leftovers.len(), 2, "{leftovers:?}");
}

#[test]
fn missing_and_wrong_values_are_named() {
    let data = tempfile::tempdir().unwrap();
    let error = |pairs: &[(&str, &str)]| {
        from_env(&vars(pairs), data.path(), false)
            .err()
            .expect("should fail")
    };
    assert!(error(&[]).contains("SPKFEED_SOURCE_URL"));
    assert!(error(&[("SPKFEED_SOURCE_URL", "http://x")]).contains("SPKFEED_REPOS"));
    assert!(
        error(&[
            ("SPKFEED_SOURCE_URL", "http://x"),
            ("SPKFEED_REPOS", "a/b"),
            ("SPKFEED_PRIVATE", "maybe"),
        ])
        .contains("SPKFEED_PRIVATE")
    );
    assert!(error(&[("SPKFEED_SOURCE_KIND", "ftp")]).contains("ftp"));
    assert!(
        error(&[
            ("SPKFEED_SOURCE_URL", "not a url"),
            ("SPKFEED_REPOS", "a/b")
        ])
        .contains("not a url")
    );
    // Values go into the configuration as data, not as text to parse.
    assert!(
        from_env(
            &vars(&[
                (
                    "SPKFEED_SOURCE_URL",
                    "http://x\"\n[server]\nlisten=\"0.0.0.0:1\""
                ),
                ("SPKFEED_REPOS", "a/b"),
            ]),
            data.path(),
            false
        )
        .is_err()
    );
}

#[test]
fn a_public_feed_and_other_kinds() {
    let data = tempfile::tempdir().unwrap();
    let public = from_env(
        &vars(&[
            ("SPKFEED_SOURCE_KIND", "directory"),
            ("SPKFEED_SOURCE_PATH", "/srv/spk"),
            ("SPKFEED_PRIVATE", "false"),
            ("SPKFEED_TOKEN", "ignored"),
        ]),
        data.path(),
        true,
    )
    .unwrap();
    assert_eq!(public.config.feeds[0].path, "/");
    assert!(public.config.feeds[0].secret_file.is_none());
    assert!(public.feed_address.is_none());
    assert!(!data.path().join(SECRETS).exists(), "nothing to keep");

    let packages = from_env(
        &vars(&[
            ("SPKFEED_SOURCE_KIND", "forgejo-packages"),
            ("SPKFEED_SOURCE_URL", "https://git.example.com"),
            ("SPKFEED_OWNER", "org"),
        ]),
        data.path(),
        false,
    )
    .unwrap();
    assert!(matches!(
        &packages.config.sources[0].kind,
        SourceKind::ForgejoPackages { owner, .. } if owner == "org"
    ));
}

/// The binary refuses to start when a file and variables both say something.
#[test]
fn a_file_and_variables_together_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    std::fs::write(
        &file,
        "[[source]]\nid = \"d\"\nkind = \"directory\"\npath = \"/srv\"\n[[feed]]\nid = \"f\"\n",
    )
    .unwrap();
    let run = |pairs: &[(&str, &str)]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spkfeed"));
        command
            .arg("check")
            .env("SPKFEED_CONFIG", &file)
            .env("SPKFEED_LANGUAGE", "en")
            .env_remove("SPKFEED_TOKEN");
        for (k, v) in pairs {
            command.env(k, v);
        }
        command.output().unwrap()
    };
    let ok = run(&[("SPKFEED_BETA", "channel"), ("SPKFEED_REPOS", "-")]);
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let refused = run(&[("SPKFEED_TOKEN", "x"), ("SPKFEED_BETA", "always")]);
    assert!(!refused.status.success());
    let message = String::from_utf8_lossy(&refused.stderr);
    assert!(
        message.contains("SPKFEED_TOKEN, SPKFEED_BETA") && !message.contains("x,"),
        "{message}"
    );
}
