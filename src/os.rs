//! The operating systems ChromeDriver runs on, after `Laravel\Dusk\OperatingSystem`.

/// Every operating system ID, as Dusk names them.
pub const ALL: [&str; 6] = ["linux", "linux-arm", "mac", "mac-intel", "mac-arm", "win"];

/// The ID of the operating system the process runs on: `linux`, `linux-arm`, `mac-intel`,
/// `mac-arm`, or `win`.
#[must_use]
pub fn id() -> &'static str {
    if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "mac-arm"
        } else if cfg!(target_arch = "x86_64") {
            "mac-intel"
        } else {
            "mac"
        }
    } else if cfg!(target_arch = "aarch64") {
        "linux-arm"
    } else {
        "linux"
    }
}

/// Whether the process runs on macOS.
#[must_use]
pub const fn on_mac() -> bool {
    cfg!(target_os = "macos")
}

/// Whether the process runs on Windows.
#[must_use]
pub const fn on_windows() -> bool {
    cfg!(windows)
}

/// The commands that print the installed Chrome's version on `os`.
///
/// # Errors
///
/// Fails for an unknown operating system.
pub fn chrome_version_commands(os: &str) -> Result<&'static [&'static str], String> {
    const LINUX: &[&str] = &[
        "/usr/bin/google-chrome --version",
        "/usr/bin/chromium-browser --version",
        "/usr/bin/chromium --version",
        "/usr/bin/google-chrome-stable --version",
    ];
    const MAC: &[&str] = &[
        "/Applications/Google\\ Chrome\\ for\\ Testing.app/Contents/MacOS/Google\\ Chrome\\ for\\ Testing --version",
        "/Applications/Google\\ Chrome.app/Contents/MacOS/Google\\ Chrome --version",
    ];
    const WIN: &[&str] = &["reg query \"HKEY_CURRENT_USER\\Software\\Google\\Chrome\\BLBeacon\" /v version"];

    match os {
        "linux" | "linux-arm" => Ok(LINUX),
        "mac" | "mac-intel" | "mac-arm" => Ok(MAC),
        "win" => Ok(WIN),
        _ => Err(format!("Unable to find commands for Operating System [{os}]")),
    }
}

/// The platform slug of ChromeDriver's downloads for `os`, for ChromeDriver `version` when given.
/// Before Chrome 115, the Mac downloads had other names.
///
/// # Errors
///
/// Fails for an unknown operating system.
pub fn chrome_driver_slug(os: &str, version: Option<&str>) -> Result<&'static str, String> {
    let slug = match os {
        "linux" => "linux64",
        "linux-arm" => "linux-arm64",
        "mac" | "mac-intel" => "mac-x64",
        "mac-arm" => "mac-arm64",
        "win" => "win32",
        _ => return Err(format!("Unable to find ChromeDriver slug for Operating System [{os}]")),
    };
    if let Some(version) = version
        && compare_versions(version, "115.0").is_lt()
    {
        if slug == "mac-arm64" {
            return Ok(if compare_versions(version, "106.0.5249").is_lt() {
                "mac64_m1"
            } else {
                "mac_arm64"
            });
        } else if slug == "mac-x64" {
            return Ok("mac64");
        }
    }
    Ok(slug)
}

/// The ChromeDriver binary's file name for `os`, such as `chromedriver-mac-arm`.
#[must_use]
pub fn binary_name(os: &str) -> String {
    if os == "win" {
        "chromedriver-win.exe".to_owned()
    } else {
        format!("chromedriver-{os}")
    }
}

/// Compare dotted versions numerically, as PHP's `version_compare` does for plain numbers.
#[must_use]
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|part| part.trim().parse().unwrap_or(0)).collect() };
    let (a, b) = (parts(a), parts(b));
    for i in 0..a.len().max(b.len()) {
        match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) if x != y => return x.cmp(y),
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            _ => {}
        }
    }
    std::cmp::Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_follow_chrome_for_testing() {
        assert_eq!(chrome_driver_slug("linux", None).unwrap(), "linux64");
        assert_eq!(
            chrome_driver_slug("mac-arm", Some("120.0.6099.109")).unwrap(),
            "mac-arm64"
        );
        assert_eq!(
            chrome_driver_slug("mac-arm", Some("110.0.5481.77")).unwrap(),
            "mac_arm64"
        );
        assert_eq!(
            chrome_driver_slug("mac-arm", Some("105.0.5195.52")).unwrap(),
            "mac64_m1"
        );
        assert_eq!(chrome_driver_slug("mac-intel", Some("114.0.5735.90")).unwrap(), "mac64");
        assert_eq!(chrome_driver_slug("win", Some("100.0")).unwrap(), "win32");
        assert!(chrome_driver_slug("beos", None).is_err());
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(compare_versions("114.0.5735.90", "115.0").is_lt());
        assert!(compare_versions("115", "115.0").is_lt());
        assert!(compare_versions("153.0.1", "153.0").is_gt());
        assert!(compare_versions("2.9", "2.10").is_lt());
    }

    #[test]
    fn binaries_are_named_per_os() {
        assert_eq!(binary_name("win"), "chromedriver-win.exe");
        assert_eq!(binary_name("linux-arm"), "chromedriver-linux-arm");
        assert!(ALL.contains(&id()));
    }
}
