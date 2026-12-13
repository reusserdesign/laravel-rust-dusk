//! Finding, starting, and stopping ChromeDriver, after `Laravel\Dusk\Chrome\ChromeProcess` and
//! the `DuskTestCase` stub's `driver` method.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::process::{Child, Command};

use crate::os;
use crate::webdriver::WebDriver;

/// Whether the environment variable `name` is set to anything but an empty value, `0`, or `false`.
pub(crate) fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| !matches!(value.trim().to_ascii_lowercase().as_str(), "" | "0" | "false"))
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.trim().is_empty())
}

/// The directory `dusk:chrome-driver` installs ChromeDriver in: `laravel-dusk` in the user's
/// cache directory, such as `~/Library/Caches/laravel-dusk` on macOS or `~/.cache/laravel-dusk`
/// on Linux.
#[must_use]
pub fn install_dir() -> PathBuf {
    let cache = if os::on_windows() {
        env_value("LOCALAPPDATA").map(PathBuf::from)
    } else if os::on_mac() {
        env_value("HOME").map(|home| PathBuf::from(home).join("Library/Caches"))
    } else {
        env_value("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| env_value("HOME").map(|home| PathBuf::from(home).join(".cache")))
    };

    cache.unwrap_or_else(std::env::temp_dir).join("laravel-dusk")
}

/// The ChromeDriver binary to run: `DUSK_CHROMEDRIVER`, then the one `dusk:chrome-driver`
/// installed for this operating system, then `chromedriver` on the `PATH`, then the one in
/// `CHROMEWEBDRIVER`, which GitHub's runners set.
#[must_use]
pub fn find_chromedriver() -> Option<PathBuf> {
    if let Some(path) = env_value("DUSK_CHROMEDRIVER") {
        return Some(PathBuf::from(path));
    }
    let installed = install_dir().join(os::binary_name(os::id()));
    if installed.is_file() {
        return Some(installed);
    }
    let name = if os::on_windows() {
        "chromedriver.exe"
    } else {
        "chromedriver"
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    env_value("CHROMEWEBDRIVER")
        .map(|dir| Path::new(&dir).join(name))
        .filter(|path| path.is_file())
}

/// A ChromeDriver process that this process started. Dropping it stops it.
#[derive(Debug)]
pub struct ChromeDriver {
    child: Child,
    url: String,
}

impl ChromeDriver {
    /// Start `binary` on a free port, with `arguments`, and wait until it's ready.
    ///
    /// # Errors
    ///
    /// Fails when it doesn't start, or isn't ready within ten seconds.
    pub async fn start(binary: &Path, arguments: &[String]) -> Result<Self, String> {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map_err(|error| format!("no free port for ChromeDriver: {error}"))?
            .port();
        let mut command = Command::new(binary);
        command
            .arg(format!("--port={port}"))
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if !os::on_mac() && !os::on_windows() && std::env::var_os("DISPLAY").is_none() {
            command.env("DISPLAY", ":0");
        }
        let child = command.spawn().map_err(|error| {
            format!(
                "Invalid path to Chromedriver [{}]: {error}. Make sure to install the Chromedriver first by running the dusk:chrome-driver command.",
                binary.display()
            )
        })?;
        let driver = Self {
            child,
            url: format!("http://127.0.0.1:{port}"),
        };
        let client = WebDriver::new(&driver.url);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            if client.ready().await {
                return Ok(driver);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(format!(
            "ChromeDriver [{}] didn't start within 10 seconds.",
            binary.display()
        ))
    }

    /// Where it listens, such as `http://127.0.0.1:9515`.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Stop it.
    pub fn stop(&mut self) {
        let _ = self.child.start_kill();
    }
}

impl Drop for ChromeDriver {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Chrome's options.
#[derive(Debug, Clone)]
pub struct ChromeOptions {
    /// Show the browser's window instead of running headless. `DUSK_HEADLESS_DISABLED` sets it,
    /// which `dusk --browse` does.
    pub headed: bool,
    /// Start the window maximized instead of at 1920×1080. `DUSK_START_MAXIMIZED` sets it.
    pub maximized: bool,
    /// The Chrome binary, from `DUSK_CHROME_BINARY`, when not the installed Chrome.
    pub binary: Option<String>,
    /// More arguments for Chrome, from `DUSK_CHROME_ARGS`.
    pub arguments: Vec<String>,
}

impl ChromeOptions {
    /// The options the environment sets.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            headed: env_flag("DUSK_HEADLESS_DISABLED"),
            maximized: env_flag("DUSK_START_MAXIMIZED"),
            binary: env_value("DUSK_CHROME_BINARY"),
            arguments: env_value("DUSK_CHROME_ARGS")
                .map(|args| args.split_whitespace().map(str::to_owned).collect())
                .unwrap_or_default(),
        }
    }

    /// Chrome's arguments, as Dusk's `DuskTestCase` passes them.
    #[must_use]
    pub fn chrome_arguments(&self) -> Vec<String> {
        let mut arguments = vec![
            if self.maximized {
                "--start-maximized".to_owned()
            } else {
                "--window-size=1920,1080".to_owned()
            },
            "--disable-search-engine-choice-screen".to_owned(),
            "--disable-smooth-scrolling".to_owned(),
        ];
        if !self.headed {
            arguments.push("--disable-gpu".to_owned());
            arguments.push("--headless=new".to_owned());
        }
        arguments.extend(self.arguments.iter().cloned());
        arguments
    }

    /// The session's capabilities, which also keep the console's log.
    #[must_use]
    pub fn capabilities(&self) -> Value {
        let mut options = json!({ "args": self.chrome_arguments() });
        if let Some(binary) = &self.binary {
            options["binary"] = json!(binary);
        }
        json!({
            "browserName": "chrome",
            "goog:chromeOptions": options,
            "goog:loggingPrefs": { "browser": "ALL" },
        })
    }
}

impl Default for ChromeOptions {
    fn default() -> Self {
        Self::from_env()
    }
}

/// Whether a session couldn't start because Chrome isn't there, rather than because of a mistake.
pub(crate) fn chrome_missing(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("cannot find chrome binary")
        || message.contains("no chrome binary")
        || message.contains("chrome not reachable")
        || message.contains("failed to start")
        || message.contains("unable to find")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_by_default() {
        let options = ChromeOptions {
            headed: false,
            maximized: false,
            binary: None,
            arguments: vec!["--no-sandbox".into()],
        };
        assert_eq!(
            options.chrome_arguments(),
            [
                "--window-size=1920,1080",
                "--disable-search-engine-choice-screen",
                "--disable-smooth-scrolling",
                "--disable-gpu",
                "--headless=new",
                "--no-sandbox"
            ]
        );
        let capabilities = options.capabilities();
        assert_eq!(capabilities["goog:loggingPrefs"]["browser"], "ALL");
        assert!(capabilities["goog:chromeOptions"].get("binary").is_none());
    }

    #[test]
    fn headed_and_maximized() {
        let options = ChromeOptions {
            headed: true,
            maximized: true,
            binary: Some("/opt/chrome".into()),
            arguments: Vec::new(),
        };
        assert_eq!(
            options.chrome_arguments(),
            [
                "--start-maximized",
                "--disable-search-engine-choice-screen",
                "--disable-smooth-scrolling"
            ]
        );
        assert_eq!(options.capabilities()["goog:chromeOptions"]["binary"], "/opt/chrome");
    }

    #[test]
    fn missing_chrome_is_recognized() {
        assert!(chrome_missing("session not created: cannot find Chrome binary"));
        assert!(!chrome_missing(
            "session not created: This version of ChromeDriver only supports Chrome version 120"
        ));
    }
}
