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

/// Command installing the patched build in place of the distribution's one.
pub fn fix(id: &str, version: &str, id_like: &str, arch: &str) -> Option<String> {
    let asset = asset(id, version, id_like, arch)?;
    let url = format!("{DOWNLOAD}/{asset}");
    Some(if asset.ends_with(".deb") {
        format!(
            "curl -fsSL -o /tmp/wkhtmltox.deb {url} \
             && sudo apt install -y /tmp/wkhtmltox.deb && rm -f /tmp/wkhtmltox.deb"
        )
    } else {
        format!(
            "sudo sh -c 'rpm -q wkhtmltopdf >/dev/null && dnf remove -y wkhtmltopdf; \
             dnf install -y {url}'"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(deb.starts_with("curl -fsSL -o /tmp/wkhtmltox.deb https://github.com/wkhtmltopdf/packaging/releases/download/0.12.6.1-3/wkhtmltox_0.12.6.1-3.bookworm_amd64.deb"));
        assert!(deb.contains("sudo apt install -y /tmp/wkhtmltox.deb"));
        let rpm = fix("fedora", "45", "", "x86_64").unwrap();
        assert!(rpm.contains("dnf remove -y wkhtmltopdf; dnf install -y https://"));
        assert!(rpm.ends_with("fedora37.x86_64.rpm'"));
        assert_eq!(fix("arch", "", "", "x86_64"), None);
    }
}
