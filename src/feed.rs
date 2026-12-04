//! Turns a Package Center request into the package list for that device.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::arch;
use crate::catalog::{Catalog, Entry};
use crate::config::BetaPolicy;
use crate::version::cmp_versions;

/// Parameters Package Center sends (measured on DSM 7.4: GET with
/// `arch`, `build`, `major`, `minor`, `micro`, `nano`, `language`, `unique`,
/// `timezone`, `package_update_channel`, sometimes `group_id`).
#[derive(Debug, Default, Deserialize)]
pub struct Query {
    pub arch: Option<String>,
    pub build: Option<String>,
    pub major: Option<String>,
    pub language: Option<String>,
    pub unique: Option<String>,
    pub package_update_channel: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub platform: String,
    pub build: u32,
    pub major: u32,
    pub language: String,
    pub unique: Option<String>,
    pub beta: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum QueryError {
    Missing,
    Invalid(&'static str),
}

fn token_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_+.-".contains(c))
}

impl Device {
    pub fn from_query(query: &Query) -> Result<Self, QueryError> {
        let (Some(platform), Some(build)) = (&query.arch, &query.build) else {
            return Err(QueryError::Missing);
        };
        if !token_ok(platform) {
            return Err(QueryError::Invalid("arch"));
        }
        let build: u32 = build.parse().map_err(|_| QueryError::Invalid("build"))?;
        let major = match &query.major {
            Some(major) => major.parse().map_err(|_| QueryError::Invalid("major"))?,
            None if build >= 40000 => 7,
            None => 6,
        };
        let language = match query.language.as_deref() {
            Some(lang) if lang.len() == 3 && lang.chars().all(|c| c.is_ascii_lowercase()) => {
                lang.to_owned()
            }
            Some(_) => return Err(QueryError::Invalid("language")),
            None => "enu".to_owned(),
        };
        // Many models end in "+". Sent as it is, it arrives here as a space, which
        // no model name contains.
        let unique = match query.unique.as_ref().map(|u| u.replace(' ', "+")) {
            Some(u) if token_ok(&u) => Some(u.to_ascii_lowercase()),
            Some(_) => return Err(QueryError::Invalid("unique")),
            None => None,
        };
        Ok(Self {
            platform: platform.to_ascii_lowercase(),
            build,
            major,
            language,
            unique,
            beta: query.package_update_channel.as_deref() == Some("beta"),
        })
    }
}

/// Whether one catalog entry may be offered to the device.
pub fn suits(entry: &Entry, device: &Device, beta: BetaPolicy) -> bool {
    let meta = &entry.meta;
    if !arch::compatible(&meta.archs, &device.platform) {
        return false;
    }
    match meta.os_min {
        Some(min) => {
            if min.build > device.build && min.build != 0 {
                return false;
            }
            if min.major > device.major {
                return false;
            }
            // DSM 7 refuses packages made for DSM 6 and older.
            if device.major >= 7 && min.major < 7 {
                return false;
            }
        }
        None if device.major >= 7 => return false,
        None => {}
    }
    if let Some(max) = meta.os_max
        && max.build != 0
        && max.build < device.build
    {
        return false;
    }
    if let Some(models) = meta.field("model") {
        let Some(unique) = &device.unique else {
            return false;
        };
        if !models
            .split_whitespace()
            .any(|m| m.eq_ignore_ascii_case(unique))
        {
            return false;
        }
    }
    match beta {
        BetaPolicy::Always => true,
        BetaPolicy::Never => !entry.beta,
        BetaPolicy::Channel => !entry.beta || device.beta,
    }
}

/// Specific builds win over generic ones and generic ones over noarch.
fn specificity(entry: &Entry, device: &Device) -> u8 {
    let archs = &entry.meta.archs;
    if archs
        .iter()
        .any(|a| a.eq_ignore_ascii_case(&device.platform))
    {
        2
    } else if arch::is_noarch(archs) {
        0
    } else {
        1
    }
}

/// The newest suitable version of every package.
pub fn select(
    catalog: &Catalog,
    sources: Option<&BTreeSet<usize>>,
    device: &Device,
    beta: BetaPolicy,
) -> Vec<Arc<Entry>> {
    // A package name belongs to the first source that has it, in the order of
    // the configuration. Otherwise any source could take over a package of
    // another one with a higher version number.
    let mut owner: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in &catalog.entries {
        if sources.is_none_or(|s| s.contains(&entry.source)) {
            let first = owner.entry(&entry.meta.package).or_insert(entry.source);
            *first = (*first).min(entry.source);
        }
    }
    let mut best: BTreeMap<&str, &Arc<Entry>> = BTreeMap::new();
    for entry in &catalog.entries {
        if sources.is_some_and(|s| !s.contains(&entry.source)) || !suits(entry, device, beta) {
            continue;
        }
        let name = entry.meta.package.as_str();
        if owner.get(name) != Some(&entry.source) {
            continue;
        }
        let better = best.get(name).is_none_or(|current| {
            cmp_versions(&entry.meta.version, &current.meta.version)
                .then_with(|| specificity(entry, device).cmp(&specificity(current, device)))
                .is_gt()
        });
        if better {
            best.insert(name, entry);
        }
    }
    best.into_values().cloned().collect()
}

fn web_address(text: &str) -> bool {
    reqwest::Url::parse(text).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

/// Absolute links for one entry.
pub struct Links {
    pub download: String,
    pub icons: Vec<String>,
    pub icon_retina: Option<String>,
}

fn opt(meta: &crate::spk::SpkMeta, key: &str) -> Value {
    meta.field(key)
        .map_or(Value::Null, |v| Value::String(v.to_owned()))
}

/// One package in the format Package Center expects (the same fields as
/// SynoCommunity's spkrepo for DSM 7).
pub fn render_entry(entry: &Entry, device: &Device, links: Links) -> Value {
    let meta = &entry.meta;
    let startable = meta.flag("startable").or_else(|| meta.flag("ctl_stop"));
    let qinst = !meta.has_license && !meta.install_wizard;
    let qupgrade = !meta.has_license && !meta.upgrade_wizard;
    let mut value = json!({
        "package": meta.package,
        "version": meta.version,
        "dname": meta.localized("displayname", &device.language).unwrap_or(&meta.package),
        "desc": meta.localized("description", &device.language).unwrap_or_default(),
        "price": 0,
        "download_count": 0,
        "recent_download_count": 0,
        "link": links.download,
        "size": entry.size,
        "md5": entry.md5,
        "thumbnail": links.icons,
        "snapshot": [],
        "qinst": qinst,
        "qupgrade": qupgrade,
        "qstart": qinst && startable != Some(false),
        "deppkgs": opt(meta, "install_dep_packages"),
        "conflictpkgs": opt(meta, "install_conflict_packages"),
        "depsers": opt(meta, "install_dep_services"),
    });
    let object = value.as_object_mut().expect("json object");
    for (key, info_key) in [
        ("maintainer", "maintainer"),
        ("maintainer_url", "maintainer_url"),
        ("distributor", "distributor"),
        ("distributor_url", "distributor_url"),
        ("support_url", "support_url"),
        ("helpurl", "helpurl"),
        ("report_url", "report_url"),
    ] {
        // DSM shows these as links, so nothing but web addresses gets through.
        if let Some(v) = meta.field(info_key)
            && (!key.ends_with("url") || web_address(v))
        {
            object.insert(key.to_owned(), Value::String(v.to_owned()));
        }
    }
    if let Some(changelog) = meta.localized("changelog", &device.language) {
        object.insert("changelog".to_owned(), Value::String(changelog.to_owned()));
    }
    if let Some(retina) = links.icon_retina {
        object.insert(
            "thumbnail_retina".to_owned(),
            json!([retina.clone(), retina]),
        );
    }
    if let Some(startable) = startable {
        object.insert(
            "startable".to_owned(),
            Value::String(if startable { "yes" } else { "no" }.to_owned()),
        );
    }
    for flag in [
        "silent_install",
        "silent_upgrade",
        "silent_uninstall",
        "auto_upgrade_from",
    ] {
        if let Some(v) = meta.field(flag) {
            object.insert(flag.to_owned(), Value::String(v.to_owned()));
        }
    }
    // No "beta" for DSM, although the entry may be one: Package Center files
    // beta packages of other sources under `beta_packages`, where its
    // interface never looks. It then shows "Update available" but only
    // offers to open the installed version. Which devices get beta versions
    // is decided by the feed's beta setting instead.
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{Artifact, Fetch};
    use crate::spk::{SpkMeta, parse_info};
    use crate::version::Firmware;

    fn entry(package: &str, version: &str, archs: &[&str], os_min: &str, beta: bool) -> Arc<Entry> {
        entry_with(package, version, archs, os_min, beta, "")
    }

    fn entry_with(
        package: &str,
        version: &str,
        archs: &[&str],
        os_min: &str,
        beta: bool,
        extra_info: &str,
    ) -> Arc<Entry> {
        let info = parse_info(&format!(
            "package=\"{package}\"\nversion=\"{version}\"\ndisplayname=\"{package} app\"\ndisplayname_ger=\"{package} App\"\n{extra_info}"
        ));
        Arc::new(Entry {
            asset: format!("{package}-{version}-{}", archs.join("_")),
            source: 0,
            artifact: Artifact {
                id: package.into(),
                revision: "1".into(),
                file_name: format!("{package}.spk"),
                size: Some(1),
                prerelease: false,
                fetch: Fetch::Http("http://x".into()),
                public_url: None,
            },
            meta: SpkMeta {
                package: package.into(),
                version: version.into(),
                archs: archs.iter().map(|s| (*s).into()).collect(),
                os_min: Firmware::parse(os_min),
                os_max: None,
                info,
                has_license: false,
                install_wizard: false,
                upgrade_wizard: false,
                icon_72: None,
                icon_256: None,
                icon_72_id: None,
                icon_256_id: None,
            },
            md5: "00".into(),
            sha256: "00".into(),
            size: 1,
            beta,
        })
    }

    fn device(platform: &str, build: u32, beta: bool) -> Device {
        Device::from_query(&Query {
            arch: Some(platform.into()),
            build: Some(build.to_string()),
            major: None,
            language: Some("ger".into()),
            unique: Some(format!("synology_{platform}_920+")),
            package_update_channel: beta.then(|| "beta".into()),
        })
        .unwrap()
    }

    fn catalog(entries: Vec<Arc<Entry>>) -> Catalog {
        let mut catalog = Catalog::default();
        catalog.entries = entries;
        catalog
    }

    #[test]
    fn parses_measured_dsm_query() {
        let query: Query = serde_urlencoded_like(
            "package_update_channel=beta&unique=synology_kvmx64_virtualdsm&build=90080&language=enu&major=7&micro=1&arch=kvmx64&minor=4&timezone=UTC&nano=0",
        );
        let device = Device::from_query(&query).unwrap();
        assert_eq!(device.platform, "kvmx64");
        assert_eq!(device.build, 90080);
        assert!(device.beta);
    }

    fn serde_urlencoded_like(text: &str) -> Query {
        let pairs: BTreeMap<String, String> = text
            .split('&')
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        serde_json::from_value(serde_json::to_value(pairs).unwrap()).unwrap()
    }

    #[test]
    fn rejects_bad_queries() {
        assert_eq!(
            Device::from_query(&Query::default()).unwrap_err(),
            QueryError::Missing
        );
        let bad = Query {
            arch: Some("x86_64<script>".into()),
            build: Some("1".into()),
            ..Query::default()
        };
        assert!(matches!(
            Device::from_query(&bad),
            Err(QueryError::Invalid("arch"))
        ));
    }

    #[test]
    fn picks_newest_compatible_version() {
        let catalog = catalog(vec![
            entry("a", "1.0-1", &["noarch"], "7.0-40000", false),
            entry("a", "1.1-1", &["noarch"], "7.0-40000", false),
            entry("a", "2.0-1", &["noarch"], "7.4-99999", false),
            entry("b", "1.0-1", &["aarch64"], "7.0-40000", false),
            entry("c", "1.0-1", &["noarch"], "6.2-25556", false),
        ]);
        let picked = select(
            &catalog,
            None,
            &device("geminilake", 90080, false),
            BetaPolicy::Channel,
        );
        let names: Vec<_> = picked
            .iter()
            .map(|e| (e.meta.package.as_str(), e.meta.version.as_str()))
            .collect();
        assert_eq!(names, vec![("a", "1.1-1")]);
    }

    #[test]
    fn beta_follows_channel() {
        let catalog = catalog(vec![
            entry("a", "1.0-1", &["noarch"], "7.0-40000", false),
            entry("a", "1.1-1", &["noarch"], "7.0-40000", true),
        ]);
        let stable = select(
            &catalog,
            None,
            &device("geminilake", 90080, false),
            BetaPolicy::Channel,
        );
        assert_eq!(stable[0].meta.version, "1.0-1");
        let beta = select(
            &catalog,
            None,
            &device("geminilake", 90080, true),
            BetaPolicy::Channel,
        );
        assert_eq!(beta[0].meta.version, "1.1-1");
        let never = select(
            &catalog,
            None,
            &device("geminilake", 90080, true),
            BetaPolicy::Never,
        );
        assert_eq!(never[0].meta.version, "1.0-1");
    }

    #[test]
    fn specific_build_beats_noarch_of_same_version() {
        let catalog = catalog(vec![
            entry("a", "1.0-1", &["noarch"], "7.0-40000", false),
            entry("a", "1.0-1", &["geminilake"], "7.0-40000", false),
        ]);
        let picked = select(
            &catalog,
            None,
            &device("geminilake", 90080, false),
            BetaPolicy::Channel,
        );
        assert_eq!(picked[0].meta.archs, vec!["geminilake"]);
    }

    #[test]
    fn plus_models_with_and_without_encoding() {
        let parse = |unique: &str| {
            let uri = format!("/?arch=geminilake&build=81180&unique={unique}")
                .parse()
                .unwrap();
            let query = axum::extract::Query::<Query>::try_from_uri(&uri).unwrap().0;
            Device::from_query(&query).map(|device| device.unique.unwrap())
        };
        // "+" means a space in a query; a device may send it as it is.
        for unique in [
            "synology_geminilake_920%2B",
            "synology_geminilake_920%2b",
            "synology_geminilake_920+",
        ] {
            assert_eq!(
                parse(unique).as_deref(),
                Ok("synology_geminilake_920+"),
                "{unique}"
            );
        }
        assert_eq!(
            parse("synology_v1000_rs822rp+").as_deref(),
            Ok("synology_v1000_rs822rp+")
        );
        assert_eq!(
            parse("synology_kvmx64_virtualdsm").as_deref(),
            Ok("synology_kvmx64_virtualdsm")
        );
        // Nothing else became acceptable.
        for unique in [
            "",
            "a%0Ab",
            "a%09b",
            "a%22b",
            "a%3Cb",
            "a%2Fb",
            "a%C2%A0b",
            &"a+".repeat(49),
        ] {
            assert_eq!(
                parse(unique),
                Err(QueryError::Invalid("unique")),
                "{unique}"
            );
        }
        // A platform has no "+", so a space stays an error there.
        let uri = "/?arch=geminilake+&build=81180".parse().unwrap();
        let query = axum::extract::Query::<Query>::try_from_uri(&uri).unwrap().0;
        assert_eq!(
            Device::from_query(&query).map(|_| ()),
            Err(QueryError::Invalid("arch"))
        );
    }

    #[test]
    fn model_restriction_uses_unique() {
        let catalog = catalog(vec![entry_with(
            "a",
            "1.0-1",
            &["noarch"],
            "7.0-40000",
            false,
            "model=\"synology_geminilake_920+ synology_apollolake_918+\"\n",
        )]);
        assert_eq!(
            select(
                &catalog,
                None,
                &device("geminilake", 90080, false),
                BetaPolicy::Channel
            )
            .len(),
            1
        );
        assert!(
            select(
                &catalog,
                None,
                &device("v1000", 90080, false),
                BetaPolicy::Channel
            )
            .is_empty()
        );
    }

    #[test]
    fn another_source_cannot_take_over_a_package() {
        let mut foreign =
            Arc::try_unwrap(entry("a", "99.0-1", &["noarch"], "7.0-40000", false)).unwrap();
        foreign.source = 1;
        let catalog = catalog(vec![
            Arc::new(foreign),
            entry("a", "1.0-1", &["noarch"], "7.0-40000", false),
        ]);
        let picked = select(
            &catalog,
            None,
            &device("geminilake", 90080, false),
            BetaPolicy::Channel,
        );
        assert_eq!(picked[0].meta.version, "1.0-1");
        let only = BTreeSet::from([1]);
        let picked = select(
            &catalog,
            Some(&only),
            &device("geminilake", 90080, false),
            BetaPolicy::Channel,
        );
        assert_eq!(picked[0].meta.version, "99.0-1");
    }

    #[test]
    fn only_web_addresses_become_links() {
        let e = entry_with(
            "a",
            "1-1",
            &["noarch"],
            "7.0-40000",
            false,
            "maintainer_url=\"javascript:alert(1)\"\nsupport_url=\"https://example.com/\"\nhelpurl=\"data:text/html,x\"\n",
        );
        let links = Links {
            download: String::new(),
            icons: vec![],
            icon_retina: None,
        };
        let value = render_entry(&e, &device("geminilake", 90080, false), links);
        assert!(value.get("maintainer_url").is_none() && value.get("helpurl").is_none());
        assert_eq!(value["support_url"], "https://example.com/");
    }

    #[test]
    fn renders_localized_entry() {
        let e = entry("a", "1.0-1", &["noarch"], "7.0-40000", true);
        let value = render_entry(
            &e,
            &device("geminilake", 90080, true),
            Links {
                download: "https://x/dl".into(),
                icons: vec!["https://x/i.png".into()],
                icon_retina: None,
            },
        );
        assert_eq!(value["dname"], "a App");
        assert_eq!(value["link"], "https://x/dl");
        assert!(
            value.get("beta").is_none(),
            "DSM would hide the update of a beta package from another source"
        );
        assert_eq!(value["qinst"], true);
        assert!(value["deppkgs"].is_null());
    }
}
