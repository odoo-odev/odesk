//! The wkhtmltopdf build Odoo needs: the official "patched qt" packages of
//! wkhtmltopdf/packaging, picked for the distribution and architecture.

const RELEASE: &str = "0.12.6.1-3";
pub const RELEASE_PAGE: &str = "https://github.com/wkhtmltopdf/packaging/releases/tag/0.12.6.1-3";
const DOWNLOAD: &str = "https://github.com/wkhtmltopdf/packaging/releases/download/0.12.6.1-3";

/// `"22.04"` → `(22, 4)`, missing parts as 0.
fn version_tuple(version: &str) -> (u32, u32) {
    let mut it = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// Distribution tag of the release assets for an os-release `ID`, `VERSION_ID` and
/// `ID_LIKE`.
fn dist(id: &str, version: &str, id_like: &str) -> Option<&'static str> {
    let tokens: Vec<&str> = std::iter::once(id)
        .chain(id_like.split_whitespace())
        .collect();
    let like = |names: &[&str]| tokens.iter().any(|t| names.contains(t));
    let (major, _) = version_tuple(version);
    // Before fedora: RHEL rebuilds list it in their ID_LIKE.
    if like(&["rhel", "centos", "rocky", "almalinux"]) {
        return match major {
            8 => Some("almalinux8"),
            9 => Some("almalinux9"),
            _ => None,
        };
    }
    if like(&["fedora"]) {
        return Some("fedora37");
    }
    if id == "ubuntu" {
        return (version_tuple(version) >= (22, 4)).then_some("jammy");
    }
    if like(&["ubuntu"]) {
        return Some("jammy");
    }
    if like(&["debian"]) {
        return match major {
            11 => Some("bullseye"),
            // 0: no VERSION_ID, as on testing / sid.
            0 | 12.. => Some("bookworm"),
            _ => None,
        };
    }
    None
}

/// Name of the release asset for this system, `None` when there is none.
pub fn asset(id: &str, version: &str, id_like: &str, arch: &str) -> Option<String> {
    let dist = dist(id, version, id_like)?;
    let deb = matches!(dist, "jammy" | "bookworm" | "bullseye");
    let arch = match (deb, arch) {
        (true, "x86_64") => "amd64",
        (true, "aarch64") => "arm64",
        (false, "x86_64") => "x86_64",
        (false, "aarch64") if dist != "fedora37" => "aarch64",
        _ => return None,
    };
    Some(if deb {
        format!("wkhtmltox_{RELEASE}.{dist}_{arch}.deb")
    } else {
        format!("wkhtmltox-{RELEASE}.{dist}.{arch}.rpm")
    })
}

/// SHA-256 of each asset [`asset`] can name, computed from the release: the package is
/// installed as root, so a download that differs is never installed.
const SHA256: &[(&str, &str)] = &[
    (
        "wkhtmltox_0.12.6.1-3.jammy_amd64.deb",
        "4f723b2691ad8638a9df960e0421d346d7315083e3583a334f33362280ddba15",
    ),
    (
        "wkhtmltox_0.12.6.1-3.jammy_arm64.deb",
        "2095f20256661ebf0983b9311168596c9d012666e21a94bc24f304db6ac69ec5",
    ),
    (
        "wkhtmltox_0.12.6.1-3.bookworm_amd64.deb",
        "98ba0d157b50d36f23bd0dedf4c0aa28c7b0c50fcdcdc54aa5b6bbba81a3941d",
    ),
    (
        "wkhtmltox_0.12.6.1-3.bookworm_arm64.deb",
        "b6606157b27c13e044d0abbe670301f88de4e1782afca4f9c06a5817f3e03a9c",
    ),
    (
        "wkhtmltox_0.12.6.1-3.bullseye_amd64.deb",
        "9c687f0c58cf50e01f2a6375d2e34372f8feeec56a84690ea113d298fccadd98",
    ),
    (
        "wkhtmltox_0.12.6.1-3.bullseye_arm64.deb",
        "e73435a82cf21ba0387bfee32a193f221fa43e48dda6ed38b12e4c1b70c69728",
    ),
    (
        "wkhtmltox-0.12.6.1-3.almalinux8.x86_64.rpm",
        "049e40347bddec37a03ad61766135e1b190484949dbecff84d1435bbb63e8b0d",
    ),
    (
        "wkhtmltox-0.12.6.1-3.almalinux8.aarch64.rpm",
        "410cb67e4ea4293baf538a5af6bd403107c82bc28c6fdc193a107ecd0169300b",
    ),
    (
        "wkhtmltox-0.12.6.1-3.almalinux9.x86_64.rpm",
        "357a587c82f1c8a5faf78cebb0a387f780ca51db81d9d8350af27e0bc603524b",
    ),
    (
        "wkhtmltox-0.12.6.1-3.almalinux9.aarch64.rpm",
        "fa3545bfb64666f0492b7673e0b58feefe56f34af0bf88916d0269f57ae36479",
    ),
    (
        "wkhtmltox-0.12.6.1-3.fedora37.x86_64.rpm",
        "59782f518e50ed074ef41356452f5229a72e6659c3afc2b352c20c916da63d3f",
    ),
];

/// Command installing the patched build in place of the distribution's one: downloaded
/// to a private temporary folder, checked against [`SHA256`], then installed.
pub fn fix(id: &str, version: &str, id_like: &str, arch: &str) -> Option<String> {
    let asset = asset(id, version, id_like, arch)?;
    let sha = SHA256.iter().find(|(name, _)| *name == asset)?.1;
    let url = format!("{DOWNLOAD}/{asset}");
    let install = if asset.ends_with(".deb") {
        "sudo apt install -y \"$f\"".to_string()
    } else {
        "sudo sh -c 'rpm -q wkhtmltopdf >/dev/null && dnf remove -y wkhtmltopdf; \
         dnf install -y \"$0\"' \"$f\""
            .to_string()
    };
    Some(format!(
        "(d=$(mktemp -d) && trap 'rm -rf \"$d\"' EXIT && f=\"$d/{asset}\" \
         && curl -fsSL -o \"$f\" {url} \
         && echo \"{sha}  $f\" | sha256sum -c - && {install})"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_asset_has_a_checksum() {
        let systems = [
            ("ubuntu", "24.04", ""),
            ("debian", "11", ""),
            ("debian", "12", ""),
            ("fedora", "45", ""),
            ("rocky", "8", "rhel centos fedora"),
            ("almalinux", "9", "rhel centos fedora"),
        ];
        for (id, version, like) in systems {
            for arch in ["x86_64", "aarch64"] {
                if asset(id, version, like, arch).is_some() {
                    let fix = fix(id, version, like, arch).expect("a checksum");
                    assert!(fix.contains("sha256sum -c"), "{fix}");
                    assert!(!fix.contains("/tmp/"), "{fix}");
                }
            }
        }
    }

    fn a(id: &str, version: &str, like: &str, arch: &str) -> Option<String> {
        asset(id, version, like, arch)
    }

    #[test]
    fn fedora_is_x86_64_only() {
        assert_eq!(
            a("fedora", "45", "", "x86_64").as_deref(),
            Some("wkhtmltox-0.12.6.1-3.fedora37.x86_64.rpm")
        );
        assert_eq!(a("fedora", "45", "", "aarch64"), None);
    }

    #[test]
    fn rhel_family_maps_to_almalinux() {
        assert_eq!(
            a("rocky", "9.4", "rhel centos fedora", "x86_64").as_deref(),
            Some("wkhtmltox-0.12.6.1-3.almalinux9.x86_64.rpm")
        );
        assert_eq!(
            a("almalinux", "8.10", "rhel centos fedora", "aarch64").as_deref(),
            Some("wkhtmltox-0.12.6.1-3.almalinux8.aarch64.rpm")
        );
        assert_eq!(
            a("centos", "9", "rhel fedora", "x86_64").as_deref(),
            Some("wkhtmltox-0.12.6.1-3.almalinux9.x86_64.rpm")
        );
        assert_eq!(a("rhel", "10.0", "fedora", "x86_64"), None);
    }

    #[test]
    fn ubuntu_and_derivatives_use_jammy() {
        assert_eq!(
            a("ubuntu", "24.04", "debian", "x86_64").as_deref(),
            Some("wkhtmltox_0.12.6.1-3.jammy_amd64.deb")
        );
        assert_eq!(
            a("ubuntu", "22.04", "debian", "aarch64").as_deref(),
            Some("wkhtmltox_0.12.6.1-3.jammy_arm64.deb")
        );
        assert_eq!(a("ubuntu", "20.04", "debian", "x86_64"), None);
        assert_eq!(
            a("linuxmint", "22", "ubuntu debian", "x86_64").as_deref(),
            Some("wkhtmltox_0.12.6.1-3.jammy_amd64.deb")
        );
    }

    #[test]
    fn debian_versions() {
        assert_eq!(
            a("debian", "11", "", "x86_64").as_deref(),
            Some("wkhtmltox_0.12.6.1-3.bullseye_amd64.deb")
        );
        assert_eq!(
            a("debian", "13", "", "aarch64").as_deref(),
            Some("wkhtmltox_0.12.6.1-3.bookworm_arm64.deb")
        );
        assert_eq!(
            a("debian", "", "", "x86_64").as_deref(),
            Some("wkhtmltox_0.12.6.1-3.bookworm_amd64.deb")
        );
        assert_eq!(a("debian", "10", "", "x86_64"), None);
    }

    #[test]
    fn unsupported_systems() {
        assert_eq!(a("arch", "", "", "x86_64"), None);
        assert_eq!(
            a("opensuse-tumbleweed", "2025", "opensuse suse", "x86_64"),
            None
        );
        assert_eq!(a("macos", "15.1", "", "aarch64"), None);
        assert_eq!(a("debian", "12", "", "riscv64"), None);
    }

    #[test]
    fn fix_commands() {
        let deb = fix("debian", "12", "", "x86_64").unwrap();
        assert!(deb.contains("curl -fsSL -o \"$f\" https://github.com/wkhtmltopdf/packaging/releases/download/0.12.6.1-3/wkhtmltox_0.12.6.1-3.bookworm_amd64.deb"));
        assert!(
            deb.contains("98ba0d157b50d36f23bd0dedf4c0aa28c7b0c50fcdcdc54aa5b6bbba81a3941d  $f")
        );
        assert!(deb.contains("&& sudo apt install -y \"$f\")"));
        let rpm = fix("fedora", "45", "", "x86_64").unwrap();
        assert!(rpm.contains("dnf remove -y wkhtmltopdf; dnf install -y \"$0\"' \"$f\""));
        assert!(rpm.contains("fedora37.x86_64.rpm"));
        assert_eq!(fix("arch", "", "", "x86_64"), None);
    }
}
