//! Downloading ChromeDriver, after Dusk's `ChromeDriverCommand`.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::zip;
use crate::os;

/// ChromeDriver releases for Chrome before 70, by Chrome's major version.
pub const LEGACY_VERSIONS: [(u32, &str); 27] = [
    (43, "2.20"),
    (44, "2.20"),
    (45, "2.20"),
    (46, "2.21"),
    (47, "2.21"),
    (48, "2.21"),
    (49, "2.22"),
    (50, "2.22"),
    (51, "2.23"),
    (52, "2.24"),
    (53, "2.26"),
    (54, "2.27"),
    (55, "2.28"),
    (56, "2.29"),
    (57, "2.29"),
    (58, "2.31"),
    (59, "2.32"),
    (60, "2.33"),
    (61, "2.34"),
    (62, "2.35"),
    (63, "2.36"),
    (64, "2.37"),
    (65, "2.38"),
    (66, "2.40"),
    (67, "2.41"),
    (68, "2.42"),
    (69, "2.44"),
];

/// Where ChromeDriver's versions and downloads are listed, and how to reach them.
#[derive(Debug, Clone)]
pub struct Downloader {
    http: reqwest::Client,
    /// Chrome for Testing's JSON endpoints, `https://googlechromelabs.github.io/chrome-for-testing`.
    pub chrome_for_testing: String,
    /// The storage of ChromeDriver's releases before 115, `https://chromedriver.storage.googleapis.com`.
    pub legacy: String,
}

impl Downloader {
    /// A downloader through `proxy`, such as `http://127.0.0.1:9000`, that skips verifying TLS
    /// certificates when `ssl_no_verify` is set.
    ///
    /// # Errors
    ///
    /// Fails when the proxy isn't a valid URL.
    pub fn new(proxy: Option<&str>, ssl_no_verify: bool) -> Result<Self, String> {
        crate::install_crypto_provider();
        let mut builder = reqwest::Client::builder().danger_accept_invalid_certs(ssl_no_verify);
        if let Some(proxy) = proxy {
            let proxy = proxy.replacen("tcp://", "http://", 1);
            builder = builder
                .proxy(reqwest::Proxy::all(&proxy).map_err(|error| format!("Invalid proxy [{proxy}]: {error}"))?);
        }
        Ok(Self {
            http: builder.build().map_err(|error| error.to_string())?,
            chrome_for_testing: "https://googlechromelabs.github.io/chrome-for-testing".into(),
            legacy: "https://chromedriver.storage.googleapis.com".into(),
        })
    }

    async fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|error| format!("Unable to fetch contents from [{url}]: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("Unable to fetch contents from [{url}]."));
        }
        response
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|error| format!("Unable to fetch contents from [{url}]: {error}"))
    }

    async fn json(&self, url: &str) -> Result<Value, String> {
        serde_json::from_slice(&self.get(url).await?).map_err(|error| format!("[{url}] didn't return JSON: {error}"))
    }

    /// The latest stable ChromeDriver version.
    ///
    /// # Errors
    ///
    /// Fails when it can't be fetched.
    pub async fn latest_version(&self) -> Result<String, String> {
        let versions = self
            .json(&format!(
                "{}/last-known-good-versions-with-downloads.json",
                self.chrome_for_testing
            ))
            .await?;
        versions["channels"]["Stable"]["version"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "Could not get the latest ChromeDriver version.".to_owned())
    }

    async fn milestones(&self) -> Result<Value, String> {
        self.json(&format!(
            "{}/latest-versions-per-milestone-with-downloads.json",
            self.chrome_for_testing
        ))
        .await
    }

    /// The ChromeDriver version to install for `version`: the latest when `None`, a full version
    /// as it is, and for a major version, the matching release.
    ///
    /// # Errors
    ///
    /// Fails when the version can't be resolved.
    pub async fn version(&self, version: Option<&str>) -> Result<String, String> {
        let Some(version) = version.filter(|version| !version.is_empty()) else {
            return self.latest_version().await;
        };
        let Ok(major) = version.parse::<u32>() else {
            return Ok(version.to_owned());
        };
        if major < 70 {
            return LEGACY_VERSIONS
                .iter()
                .find(|(chrome, _)| *chrome == major)
                .map(|(_, driver)| (*driver).to_owned())
                .ok_or_else(|| "Could not determine the ChromeDriver version.".to_owned());
        }
        if major < 115 {
            let body = self.get(&format!("{}/LATEST_RELEASE_{major}", self.legacy)).await?;
            return Ok(String::from_utf8_lossy(&body).trim().to_owned());
        }
        let milestones = self.milestones().await?;
        milestones["milestones"][major.to_string()]["version"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "Could not determine the ChromeDriver version.".to_owned())
    }

    /// Where ChromeDriver `version` for `os` downloads from.
    ///
    /// # Errors
    ///
    /// Fails when there's no such download.
    pub async fn download_url(&self, version: &str, os: &str) -> Result<String, String> {
        let slug = os::chrome_driver_slug(os, Some(version))?;
        if os::compare_versions(version, "115.0").is_lt() {
            return Ok(format!("{}/{version}/chromedriver_{slug}.zip", self.legacy));
        }
        let milestone = version.split('.').next().unwrap_or_default();
        let milestones = self.milestones().await?;
        milestones["milestones"][milestone]["downloads"]["chromedriver"]
            .as_array()
            .and_then(|downloads| {
                downloads
                    .iter()
                    .find(|download| download["platform"] == slug)
                    .and_then(|download| download["url"].as_str())
            })
            .map(str::to_owned)
            .ok_or_else(|| "Could not get the ChromeDriver version.".to_owned())
    }

    /// Download ChromeDriver `version` for `os` into `directory`, as `chromedriver-{os}`.
    ///
    /// # Errors
    ///
    /// Fails when the download or the archive fails.
    pub async fn install(&self, version: &str, os: &str, directory: &Path) -> Result<PathBuf, String> {
        let url = self.download_url(version, os).await?;
        let archive = self
            .get(&url)
            .await
            .map_err(|_| format!("Unable to download ChromeDriver from [{url}]."))?;
        extract(&archive, os, directory)
    }
}

/// Write the ChromeDriver binary in `archive` into `directory` as `chromedriver-{os}`.
///
/// # Errors
///
/// Fails when the archive has no ChromeDriver binary, or it can't be written.
pub fn extract(archive: &[u8], os: &str, directory: &Path) -> Result<PathBuf, String> {
    let entries = zip::entries(archive)?;
    let entry = entries
        .iter()
        .find(|entry| {
            let base = entry.name.rsplit('/').next().unwrap_or_default();
            !entry.name.ends_with('/') && (base == "chromedriver" || base == "chromedriver.exe")
        })
        .ok_or_else(|| "Could not extract the ChromeDriver binary.".to_owned())?;
    let binary = zip::read(archive, entry)?;
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let path = directory.join(os::binary_name(os));
    std::fs::write(&path, binary).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|error| error.to_string())?;
    }
    Ok(path)
}

/// The installed Chrome's major version on `os`, from the first of Dusk's commands that prints
/// one.
pub async fn detect_chrome_version(os: &str) -> Option<String> {
    for command in os::chrome_version_commands(os).ok()? {
        let output = if os::on_windows() {
            tokio::process::Command::new("cmd").args(["/C", command]).output().await
        } else {
            tokio::process::Command::new("sh").args(["-c", command]).output().await
        };
        if let Ok(output) = output
            && let Some(major) = major_version(&String::from_utf8_lossy(&output.stdout))
        {
            return Some(major);
        }
    }
    None
}

/// The major version of the first four-part version in `text`, such as `120` in
/// `Google Chrome 120.0.6099.109`.
#[must_use]
pub fn major_version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if bytes[start].is_ascii_digit() && (start == 0 || !bytes[start - 1].is_ascii_digit()) {
            let rest = &text[start..];
            let candidate: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            let parts: Vec<&str> = candidate.split('.').collect();
            if parts.len() >= 4 && parts[..4].iter().all(|part| !part.is_empty()) {
                return Some(parts[0].to_owned());
            }
        }
        start += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_versions_are_read_from_chrome_output() {
        assert_eq!(major_version("Google Chrome 120.0.6099.109 \n").as_deref(), Some("120"));
        assert_eq!(
            major_version("    version    REG_SZ    131.0.6778.86").as_deref(),
            Some("131")
        );
        assert_eq!(major_version("Chromium 1.2.3"), None);
    }

    #[test]
    fn binaries_are_extracted_and_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let archive = zip::build(&[
            ("chromedriver-mac-arm64/LICENSE.chromedriver", b"license"),
            ("chromedriver-mac-arm64/chromedriver", b"binary"),
        ]);
        let path = extract(&archive, "mac-arm", dir.path()).unwrap();
        assert_eq!(path, dir.path().join("chromedriver-mac-arm"));
        assert_eq!(std::fs::read(&path).unwrap(), b"binary");

        let windows = zip::build(&[("chromedriver.exe", b"exe")]);
        let path = extract(&windows, "win", dir.path()).unwrap();
        assert_eq!(path, dir.path().join("chromedriver-win.exe"));

        assert!(extract(&zip::build(&[("README", b"x")]), "linux", dir.path()).is_err());
    }
}
