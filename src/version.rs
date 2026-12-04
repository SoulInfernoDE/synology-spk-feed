//! Package and DSM firmware version handling.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

/// Compares two package versions such as `1.0.3-1` or `0.1.14-0001`.
/// Runs of digits are compared as numbers, everything else is a separator.
/// Equal numbers fall back to a plain string comparison so the order is total.
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    let left = numbers(a);
    let right = numbers(b);
    for (x, y) in left.iter().zip(right.iter()) {
        match cmp_digit_runs(x, y) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    left.len().cmp(&right.len()).then_with(|| a.cmp(b))
}

fn numbers(version: &str) -> Vec<&str> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect()
}

fn cmp_digit_runs(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// A DSM firmware version from INFO (`os_min_ver="7.2-63134"`) or a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Firmware {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

impl Firmware {
    /// Parses `7.2-63134`, `7.2.1-69057` or `6.1-15047`. A missing build yields 0.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let (version, build) = match text.split_once('-') {
            Some((version, build)) => (version, build.trim().parse().ok()?),
            None => (text, 0),
        };
        let mut parts = version.split('.');
        let major = parts.next()?.trim().parse().ok()?;
        let minor = parts.next().map_or(Some(0), |p| p.trim().parse().ok())?;
        Some(Self {
            major,
            minor,
            build,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(cmp_versions("1.0.10-1", "1.0.9-1"), Ordering::Greater);
        assert_eq!(cmp_versions("0.1.14-0001", "0.1.14-0002"), Ordering::Less);
        assert_eq!(cmp_versions("2.0", "2.0-1"), Ordering::Less);
        assert_eq!(cmp_versions("1.0.3-1", "1.0.3-1"), Ordering::Equal);
        assert_eq!(cmp_versions("10.0", "9.99"), Ordering::Greater);
    }

    #[test]
    fn firmware_parses_common_forms() {
        assert_eq!(
            Firmware::parse("7.2-63134"),
            Some(Firmware {
                major: 7,
                minor: 2,
                build: 63134
            })
        );
        assert_eq!(Firmware::parse("7.2.1-69057").map(|f| f.build), Some(69057));
        assert_eq!(Firmware::parse("7.0").map(|f| f.build), Some(0));
        assert_eq!(Firmware::parse(""), None);
        assert_eq!(Firmware::parse("seven"), None);
    }
}
