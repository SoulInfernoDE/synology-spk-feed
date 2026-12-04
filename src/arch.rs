//! Maps the platform names DSM reports (`arch=geminilake`, `arch=rtd1296`, ...) to CPU
//! families, so that packages built for a generic family match every platform in it.

/// CPU family of a Synology platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    X86_64,
    Aarch64,
    Armv7,
    Armv7l,
    Armv5,
    I686,
    Ppc,
}

/// Platform names per family. Generic names come first in each list.
const TABLE: &[(Family, &[&str], &[&str])] = &[
    (
        Family::X86_64,
        &["x86_64", "x64", "amd64"],
        &[
            "apollolake",
            "avoton",
            "braswell",
            "broadwell",
            "broadwellnk",
            "broadwellnkv2",
            "broadwellntbap",
            "bromolow",
            "cedarview",
            "denverton",
            "dockerx64",
            "epyc7002",
            "epyc7003",
            "epyc7003ntb",
            "geminilake",
            "geminilakenk",
            "grantley",
            "purley",
            "kvmx64",
            "v1000",
            "v1000nk",
            "r1000",
            "r1000nk",
            "x86",
        ],
    ),
    (
        Family::Aarch64,
        &["aarch64", "armv8", "arm64"],
        &["rtd1296", "rtd1619b", "armada37xx", "cypress"],
    ),
    (
        Family::Armv7,
        &["armv7"],
        &[
            "alpine",
            "alpine4k",
            "armada370",
            "armada375",
            "armada38x",
            "armadaxp",
            "monaco",
            "comcerto2k",
            "northstarplus",
            "ipq806x",
            "dakota",
            "hawkeye",
        ],
    ),
    (Family::Armv7l, &[], &["hi3535"]),
    (Family::Armv5, &[], &["88f6281"]),
    (Family::I686, &["i686"], &["evansport"]),
    (
        Family::Ppc,
        &[],
        &["powerpc", "ppc824x", "ppc853x", "ppc854x", "qoriq"],
    ),
];

/// Family of a platform or generic architecture name.
pub fn family_of(name: &str) -> Option<Family> {
    TABLE
        .iter()
        .find(|(_, generic, platforms)| generic.contains(&name) || platforms.contains(&name))
        .map(|(family, _, _)| *family)
}

fn is_generic(name: &str) -> bool {
    TABLE.iter().any(|(_, generic, _)| generic.contains(&name))
}

/// True when a package whose INFO lists `package_archs` runs on a device that
/// reports `platform`. A package for a specific platform only matches that
/// platform; a package for a generic family matches every platform of the family.
pub fn compatible(package_archs: &[String], platform: &str) -> bool {
    let platform = platform.to_ascii_lowercase();
    let device_family = family_of(&platform);
    package_archs.iter().any(|arch| {
        let arch = arch.to_ascii_lowercase();
        arch == "noarch"
            || arch == platform
            || (is_generic(&arch) && device_family.is_some() && family_of(&arch) == device_family)
    })
}

/// True when every architecture in the list is `noarch`.
pub fn is_noarch(package_archs: &[String]) -> bool {
    !package_archs.is_empty()
        && package_archs
            .iter()
            .all(|a| a.eq_ignore_ascii_case("noarch"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archs(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn noarch_matches_everything() {
        assert!(compatible(&archs(&["noarch"]), "v1000"));
        assert!(compatible(&archs(&["noarch"]), "unknownplatform"));
    }

    #[test]
    fn generic_family_matches_its_platforms() {
        assert!(compatible(&archs(&["x86_64"]), "v1000"));
        assert!(compatible(&archs(&["x64"]), "kvmx64"));
        assert!(compatible(&archs(&["aarch64"]), "rtd1619b"));
        assert!(!compatible(&archs(&["aarch64"]), "v1000"));
        assert!(!compatible(&archs(&["x86_64"]), "armada38x"));
    }

    #[test]
    fn specific_platform_matches_only_itself() {
        assert!(compatible(&archs(&["geminilake"]), "geminilake"));
        assert!(!compatible(&archs(&["geminilake"]), "v1000"));
        assert!(compatible(&archs(&["apollolake", "v1000"]), "V1000"));
    }

    #[test]
    fn unknown_platform_only_gets_noarch_or_exact() {
        assert!(!compatible(&archs(&["x86_64"]), "future9000"));
        assert!(compatible(&archs(&["future9000"]), "future9000"));
    }
}
