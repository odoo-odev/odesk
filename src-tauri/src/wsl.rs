//! Running in WSL (WSLg shows the Linux window on the Windows desktop).
//!
//! WSLg does not pass Windows' display scaling on to GTK: on a screen set to 200 % in
//! Windows the window opened at 1280×800 real pixels, everything half its size. Before GTK
//! starts, `GDK_SCALE` is set from Windows' own setting (unless the user set it).

use std::process::Command;

/// Whether this Linux runs in WSL.
pub fn detected() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|r| r.to_lowercase().contains("microsoft"))
}

/// For the UI: in WSL the window keeps the system title bar, as other Windows windows.
#[tauri::command]
pub fn is_wsl() -> bool {
    detected()
}

/// The DPI Windows applies (96 = 100 %), from `reg.exe query` output.
fn parse_applied_dpi(out: &str) -> Option<u32> {
    let line = out.lines().find(|l| l.contains("AppliedDPI"))?;
    let hex = line.split_whitespace().last()?.strip_prefix("0x")?;
    u32::from_str_radix(hex, 16).ok().filter(|d| *d > 0)
}

/// GTK's integer scale for `dpi`: 150 % and over count as 2, 250 % and over as 3.
fn gdk_scale(dpi: u32) -> u32 {
    ((dpi + 48) / 96).max(1)
}

fn windows_dpi() -> Option<u32> {
    let key = r"HKCU\Control Panel\Desktop\WindowMetrics";
    ["reg.exe", "/mnt/c/Windows/System32/reg.exe"]
        .iter()
        .find_map(|exe| {
            let out = Command::new(exe)
                .args(["query", key, "/v", "AppliedDPI"])
                .output()
                .ok()?;
            parse_applied_dpi(&String::from_utf8_lossy(&out.stdout))
        })
}

/// Set `GDK_SCALE` from Windows' display scaling, in WSL only, when the user did not set it.
/// To be called before GTK starts and before any other thread exists.
pub fn set_display_scale() {
    if std::env::var_os("GDK_SCALE").is_some() || !detected() {
        return;
    }
    if let Some(scale) = windows_dpi().map(gdk_scale).filter(|s| *s > 1) {
        std::env::set_var("GDK_SCALE", scale.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_applied_dpi() {
        let out = "\r\nHKEY_CURRENT_USER\\Control Panel\\Desktop\\WindowMetrics\r\n    \
                   AppliedDPI    REG_DWORD    0xc0\r\n\r\n";
        assert_eq!(parse_applied_dpi(out), Some(192));
        assert_eq!(parse_applied_dpi("ERROR: not found"), None);
    }

    #[test]
    fn scale_from_dpi() {
        assert_eq!(gdk_scale(96), 1);
        assert_eq!(gdk_scale(120), 1);
        assert_eq!(gdk_scale(144), 2);
        assert_eq!(gdk_scale(192), 2);
        assert_eq!(gdk_scale(288), 3);
    }
}
