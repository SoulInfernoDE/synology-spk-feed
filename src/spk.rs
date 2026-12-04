//! Reads the metadata of an SPK (a tar archive with an INFO file and icons)
//! without unpacking it. All sizes are bounded, nothing is written to disk.

use std::collections::BTreeMap;
use std::io::Read;

use serde::{Deserialize, Serialize};

use crate::version::Firmware;

const MAX_ENTRIES: usize = 20_000;
const MAX_INFO_BYTES: u64 = 256 * 1024;
/// Icons stay in memory, so they have to be small.
const MAX_ICON_BYTES: u64 = 512 * 1024;
/// Upper bound for the data read from a gzip-compressed SPK, against gzip bombs.
const MAX_UNPACKED_BYTES: u64 = if cfg!(test) { 32 << 20 } else { 4 << 30 };
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, thiserror::Error)]
pub enum SpkError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("archive has too many entries")]
    TooManyEntries,
    #[error("INFO is missing")]
    NoInfo,
    #[error("INFO is too large")]
    InfoTooLarge,
    #[error("package or version contains characters that are not allowed")]
    BadName,
    #[error("INFO has no {0} field")]
    MissingField(&'static str),
}

/// What spkfeed keeps of an SPK.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpkMeta {
    pub package: String,
    pub version: String,
    pub archs: Vec<String>,
    pub os_min: Option<Firmware>,
    pub os_max: Option<Firmware>,
    /// Every INFO field, for localized names and descriptions.
    pub info: BTreeMap<String, String>,
    pub has_license: bool,
    pub install_wizard: bool,
    pub upgrade_wizard: bool,
    #[serde(skip)]
    pub icon_72: Option<Vec<u8>>,
    #[serde(skip)]
    pub icon_256: Option<Vec<u8>>,
    /// Content hashes of the icons once they are stored in the cache.
    pub icon_72_id: Option<String>,
    pub icon_256_id: Option<String>,
}

impl SpkMeta {
    pub fn field(&self, key: &str) -> Option<&str> {
        self.info
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        self.field(key)
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "1"))
    }

    /// Value of `key_<lang>` (for example `description_ger`), else `key`.
    pub fn localized(&self, key: &str, language: &str) -> Option<&str> {
        self.field(&format!("{key}_{language}"))
            .or_else(|| self.field(key))
    }
}

/// Parses an INFO file: `key="value"` lines, `\"` and `\\` escapes, comments with `#`.
pub fn parse_info(text: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        fields.insert(key.to_owned(), printable(&unquote(raw.trim())));
    }
    fields
}

fn plain(text: &str, longest: usize) -> bool {
    text.len() <= longest
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+~-".contains(c))
}

/// Control and direction characters can fake text in logs and on screen.
pub fn printable(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars()
        .map(|c| if hidden(c) { '\u{fffd}' } else { c })
        .collect()
}

fn unquote(raw: &str) -> String {
    let Some(inner) = raw.strip_prefix('"') else {
        return raw.to_owned();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(next) => out.push(next),
                None => break,
            },
            '"' => break,
            other => out.push(other),
        }
    }
    out
}

/// Reads INFO, icons and wizard markers from an SPK stream. Gzip-compressed
/// archives are accepted as well.
pub fn read_spk<R: Read>(reader: R) -> Result<SpkMeta, SpkError> {
    let mut reader = std::io::BufReader::new(reader);
    let gzip = {
        use std::io::BufRead;
        let head = reader.fill_buf()?;
        head.starts_with(&[0x1f, 0x8b])
    };
    if gzip {
        read_tar(flate2::read::GzDecoder::new(reader).take(MAX_UNPACKED_BYTES))
    } else {
        read_tar(reader)
    }
}

fn read_tar<R: Read>(reader: R) -> Result<SpkMeta, SpkError> {
    let mut archive = tar::Archive::new(reader);
    let mut info = None;
    let mut icon_72 = None;
    let mut icon_256 = None;
    let mut has_license = false;
    let mut install_wizard = false;
    let mut upgrade_wizard = false;

    for (index, entry) in archive.entries()?.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(SpkError::TooManyEntries);
        }
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.to_string_lossy().into_owned();
        let path = path.trim_start_matches("./");
        let size = entry.size();
        match path {
            "INFO" => {
                if size > MAX_INFO_BYTES {
                    return Err(SpkError::InfoTooLarge);
                }
                let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
                entry
                    .by_ref()
                    .take(MAX_INFO_BYTES)
                    .read_to_end(&mut bytes)?;
                info = Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            "PACKAGE_ICON.PNG" => icon_72 = read_icon(&mut entry, size)?,
            "PACKAGE_ICON_256.PNG" => icon_256 = read_icon(&mut entry, size)?,
            "LICENSE" => has_license = size > 0,
            _ => {
                if let Some(name) = path.strip_prefix("WIZARD_UIFILES/") {
                    install_wizard |= name.starts_with("install_uifile");
                    upgrade_wizard |= name.starts_with("upgrade_uifile");
                }
            }
        }
    }

    let info = parse_info(&info.ok_or(SpkError::NoInfo)?);
    let package = info
        .get("package")
        .filter(|v| !v.is_empty())
        .cloned()
        .ok_or(SpkError::MissingField("package"))?;
    let version = info
        .get("version")
        .filter(|v| !v.is_empty())
        .cloned()
        .ok_or(SpkError::MissingField("version"))?;
    if !plain(&package, 64) || !plain(&version, 64) {
        return Err(SpkError::BadName);
    }
    let archs = info
        .get("arch")
        .map(|a| a.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| vec!["noarch".to_owned()]);
    let os_min = info
        .get("os_min_ver")
        .or_else(|| info.get("firmware"))
        .and_then(|v| Firmware::parse(v));
    let os_max = info.get("os_max_ver").and_then(|v| Firmware::parse(v));

    Ok(SpkMeta {
        package,
        version,
        archs,
        os_min,
        os_max,
        info,
        has_license,
        install_wizard,
        upgrade_wizard,
        icon_72,
        icon_256,
        icon_72_id: None,
        icon_256_id: None,
    })
}

fn read_icon<R: Read>(entry: &mut R, size: u64) -> Result<Option<Vec<u8>>, SpkError> {
    if size == 0 || size > MAX_ICON_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    entry.take(MAX_ICON_BYTES).read_to_end(&mut bytes)?;
    Ok(bytes.starts_with(PNG_MAGIC).then_some(bytes))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Builds a small SPK in memory for tests.
    pub fn build_spk(info: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut add = |name: &str, data: &[u8]| {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, data).unwrap();
        };
        add("INFO", info.as_bytes());
        add("package.tgz", b"payload");
        for (name, data) in extra {
            add(name, data);
        }
        builder.into_inner().unwrap()
    }

    pub fn png() -> Vec<u8> {
        let mut data = PNG_MAGIC.to_vec();
        data.extend_from_slice(b"rest-of-png");
        data
    }

    #[test]
    fn parses_info_with_quotes_and_escapes() {
        let info = parse_info(
            "package=\"demo\"\nversion=\"1.0-1\"\n# comment\ndescription=\"say \\\"hi\\\"\"\nbad line\narch=noarch\n",
        );
        assert_eq!(info["package"], "demo");
        assert_eq!(info["description"], "say \"hi\"");
        assert_eq!(info["arch"], "noarch");
        assert_eq!(info.len(), 4);
    }

    #[test]
    fn reads_spk_metadata() {
        let icon = png();
        let spk = build_spk(
            "package=\"demo\"\nversion=\"1.2.3-4\"\narch=\"x86_64 aarch64\"\nos_min_ver=\"7.2-63134\"\ndisplayname=\"Demo\"\ndisplayname_ger=\"Vorführung\"\n",
            &[
                ("PACKAGE_ICON.PNG", &icon),
                ("PACKAGE_ICON_256.PNG", b"not a png"),
                ("LICENSE", b"GPL"),
                ("WIZARD_UIFILES/install_uifile", b"[]"),
            ],
        );
        let meta = read_spk(&spk[..]).unwrap();
        assert_eq!(meta.package, "demo");
        assert_eq!(meta.archs, vec!["x86_64", "aarch64"]);
        assert_eq!(meta.os_min.unwrap().build, 63134);
        assert!(meta.icon_72.is_some());
        assert!(meta.icon_256.is_none(), "non-PNG icons are dropped");
        assert!(meta.has_license && meta.install_wizard && !meta.upgrade_wizard);
        assert_eq!(meta.localized("displayname", "ger"), Some("Vorführung"));
        assert_eq!(meta.localized("displayname", "fre"), Some("Demo"));
    }

    #[test]
    fn rejects_spk_without_info() {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_cksum();
        builder
            .append_data(&mut header, "package.tgz", &b"x"[..])
            .unwrap();
        let data = builder.into_inner().unwrap();
        assert!(matches!(read_spk(&data[..]), Err(SpkError::NoInfo)));
    }

    #[test]
    fn rejects_names_that_are_not_plain() {
        for bad in ["a b", "../x", "a\u{202e}b", "<b>", ""] {
            let spk = build_spk(&format!("package=\"{bad}\"\nversion=\"1-1\"\n"), &[]);
            assert!(read_spk(&spk[..]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn hidden_characters_are_made_visible() {
        let info = parse_info("description=\"a\u{1b}[31m\u{202e}b\"\n");
        assert_eq!(info["description"], "a\u{fffd}[31m\u{fffd}b");
    }

    /// Damaged packages must never crash the reader or make it run away.
    #[test]
    fn survives_damaged_packages() {
        use std::io::Write;
        let good = build_spk(
            "package=\"demo\"\nversion=\"1-1\"\n",
            &[("PACKAGE_ICON.PNG", &png()), ("LICENSE", b"x")],
        );
        let mut zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        zip.write_all(&good).unwrap();
        let zipped = zip.finish().unwrap();
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % (limit as u64)).unwrap()
        };
        for round in 0..30_000 {
            let mut data = if round % 2 == 0 {
                good.clone()
            } else {
                zipped.clone()
            };
            for _ in 0..=random(8) {
                let at = random(data.len());
                data[at] = u8::try_from(random(256)).unwrap();
            }
            if round % 5 == 0 {
                data.truncate(random(data.len()));
            }
            let _ = read_spk(&data[..]);
        }
    }

    #[test]
    fn a_gzip_bomb_is_cut_off() {
        // A valid package that is only too large once it is unpacked.
        let pack = |payload: u64| {
            let zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
            let mut builder = tar::Builder::new(zip);
            let mut add = |name: &str, size: u64, data: &mut dyn Read| {
                let mut header = tar::Header::new_gnu();
                header.set_size(size);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, name, data).unwrap();
            };
            add(
                "package.tgz",
                payload,
                &mut std::io::repeat(0).take(payload),
            );
            let info = b"package=\"demo\"\nversion=\"1-1\"\n";
            add("INFO", info.len() as u64, &mut &info[..]);
            builder.into_inner().unwrap().finish().unwrap()
        };
        assert!(read_spk(&pack(MAX_UNPACKED_BYTES / 2)[..]).is_ok());
        assert!(read_spk(&pack(MAX_UNPACKED_BYTES * 2)[..]).is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(read_spk(&b"definitely not a tar archive at all"[..]).is_err());
    }
}
