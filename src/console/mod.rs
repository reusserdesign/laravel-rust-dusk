//! The `dusk` commands: `dusk`, `dusk:fails`, `dusk:install`, `dusk:chrome-driver`, `dusk:make`,
//! `dusk:page`, `dusk:component`, and `dusk:purge`.

pub mod chrome_driver;
pub mod stubs;
pub mod zip;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use laravel::console::{Console, clap};
use tokio::io::{AsyncBufReadExt as _, BufReader};

use crate::os;

/// Where browser tests live, relative to the application's root.
pub const TESTS_DIR: &str = "tests/browser";

/// The file that remembers the last run's failed tests, for `dusk:fails`.
pub const FAILURES_FILE: &str = "tests/browser/console/.failures";

fn base_path() -> PathBuf {
    laravel::config().app.base_path.clone()
}

/// Delete the files in `dir` whose names match `pattern`, where `*` matches anything. Returns how
/// many it deleted, or `None` when `dir` doesn't exist.
#[must_use]
pub fn purge_files(dir: &Path, pattern: &str) -> Option<usize> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut purged = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_file()
            && crate::assertions::wildcard_match(pattern, &name)
            && std::fs::remove_file(entry.path()).is_ok()
        {
            purged += 1;
        }
    }
    Some(purged)
}

/// The debugging files Dusk purges: failure screenshots, console logs, and page sources.
pub const DEBUGGING_FILES: [(&str, &str); 3] = [
    ("tests/browser/screenshots", "failure-*"),
    ("tests/browser/console", "*.log"),
    ("tests/browser/source", "*.txt"),
];

/// The variables of `.env.dusk.{env}`, or else `.env.dusk`, in `base`.
#[must_use]
pub fn dusk_env(base: &Path, env: &str) -> Vec<(String, String)> {
    let file = [base.join(format!(".env.dusk.{env}")), base.join(".env.dusk")]
        .into_iter()
        .find(|path| path.is_file());
    file.and_then(|path| std::fs::read_to_string(path).ok())
        .map(|contents| parse_env(&contents))
        .unwrap_or_default()
}

/// The variables of a `.env` file.
#[must_use]
pub fn parse_env(contents: &str) -> Vec<(String, String)> {
    contents
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            let value = if let Some(quoted) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
                quoted.replace("\\n", "\n").replace("\\\"", "\"")
            } else if let Some(quoted) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
                quoted.to_owned()
            } else {
                value.split(" #").next().unwrap_or_default().trim().to_owned()
            };
            Some((key.trim().to_owned(), value))
        })
        .collect()
}

/// The names of the tests a `cargo test` run's output says failed.
#[must_use]
pub fn failed_tests(output: &str) -> Vec<String> {
    let mut failed = Vec::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("test ")
            && let Some(name) = rest.strip_suffix(" ... FAILED")
            && !failed.iter().any(|existing| existing == name)
        {
            failed.push(name.trim().to_owned());
        }
    }
    failed
}

fn environment_name() -> String {
    laravel::config().app.env.to_string()
}

/// Run `cargo test --test browser -- {args}` in `base` with `env`, streaming its output, and
/// return its exit code and output.
async fn cargo_test(
    console: &mut Console,
    base: &Path,
    args: &[String],
    env: &[(String, String)],
) -> laravel::Result<(u8, String)> {
    let mut command = tokio::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    command
        .current_dir(base)
        .args(["test", "--test", "browser", "--"])
        .args(args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = command.spawn()?;
    let mut output = String::new();
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Some(line) = lines.next_line().await? {
            console.line(&line);
            output.push_str(&line);
            output.push('\n');
        }
    }
    let status = child.wait().await?;
    let code = status.code().map_or(1, |code| u8::try_from(code).unwrap_or(1));
    Ok((code, output))
}

fn run_env(browse: bool) -> Vec<(String, String)> {
    let mut env = dusk_env(&base_path(), &environment_name());
    if browse && std::env::var_os("CI").is_none() {
        env.push(("DUSK_HEADLESS_DISABLED".into(), "1".into()));
    }
    env
}

/// Run the Dusk tests for the application: `cargo test --test browser`, with the variables of
/// `.env.dusk.{APP_ENV}` or `.env.dusk`. Arguments after the options go to the test binary, such as
/// a test's name to run only it.
#[derive(clap::Parser)]
#[command(name = "dusk")]
pub struct DuskCommand {
    /// Open a browser instead of using headless mode.
    #[arg(long)]
    browse: bool,
    /// Disable output to TTY. Accepted for Dusk's sake: output never needs a TTY.
    #[arg(long)]
    without_tty: bool,
    /// Arguments for the test binary, such as a filter or `--nocapture`.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

#[laravel::console::command]
impl DuskCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let base = base_path();
        for (dir, pattern) in DEBUGGING_FILES {
            let _ = purge_files(&base.join(dir), pattern);
        }
        let (code, output) = cargo_test(console, &base, &self.args, &run_env(self.browse)).await?;
        let failures = failed_tests(&output);
        let file = base.join(FAILURES_FILE);
        if failures.is_empty() {
            let _ = std::fs::remove_file(file);
        } else {
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(file, failures.join("\n") + "\n")?;
        }
        Ok(code)
    }
}

/// Run the failing Dusk tests from the last run, one at a time, and stop on failure.
#[derive(clap::Parser)]
#[command(name = "dusk:fails")]
pub struct FailsCommand {
    /// Open a browser instead of using headless mode.
    #[arg(long)]
    browse: bool,
    /// Disable output to TTY. Accepted for Dusk's sake: output never needs a TTY.
    #[arg(long)]
    without_tty: bool,
    /// More arguments for the test binary, such as `--nocapture`.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

#[laravel::console::command]
impl FailsCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let base = base_path();
        let file = base.join(FAILURES_FILE);
        let failures: Vec<String> = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_owned)
            .collect();
        if failures.is_empty() {
            console.info("No Dusk tests failed in the last run.");
            return Ok(0);
        }
        let env = run_env(self.browse);
        let mut remaining = failures.clone();
        for name in &failures {
            let mut args = vec!["--exact".to_owned(), name.clone()];
            args.extend(self.args.iter().cloned());
            let (code, _) = cargo_test(console, &base, &args, &env).await?;
            if code != 0 {
                std::fs::write(&file, remaining.join("\n") + "\n")?;
                return Ok(code);
            }
            remaining.retain(|failed| failed != name);
        }
        let _ = std::fs::remove_file(file);
        Ok(0)
    }
}

/// Write Dusk's scaffolding into `base`: the browser test target, a home page, and the debugging
/// directories. Returns the files it created.
///
/// # Errors
///
/// Fails when a file can't be written.
pub fn scaffold(base: &Path) -> Result<Vec<PathBuf>, String> {
    let tests = base.join(TESTS_DIR);
    for dir in ["pages", "components"] {
        std::fs::create_dir_all(tests.join(dir)).map_err(|error| error.to_string())?;
    }
    for dir in ["screenshots", "console", "source"] {
        let dir = tests.join(dir);
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            std::fs::write(dir.join(".gitignore"), "*\n!.gitignore\n").map_err(|error| error.to_string())?;
        }
    }
    let mut created = Vec::new();
    for (path, contents) in [
        (tests.join("main.rs"), stubs::MAIN.to_owned()),
        (tests.join("pages/mod.rs"), stubs::PAGES.to_owned()),
        (tests.join("pages/home_page.rs"), stubs::page("HomePage")),
        (tests.join("components/mod.rs"), stubs::COMPONENTS.to_owned()),
    ] {
        if !path.is_file() {
            std::fs::write(&path, contents).map_err(|error| error.to_string())?;
            created.push(path);
        }
    }
    Ok(created)
}

/// Install Dusk into the application: the browser test target in `tests/browser`, then
/// ChromeDriver.
#[derive(clap::Parser)]
#[command(name = "dusk:install")]
pub struct InstallCommand {
    /// The proxy to download the binary through (example: "tcp://127.0.0.1:9000").
    #[arg(long)]
    proxy: Option<String>,
    /// Bypass SSL certificate verification when installing through a proxy.
    #[arg(long)]
    ssl_no_verify: bool,
}

#[laravel::console::command]
impl InstallCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        scaffold(&base_path()).map_err(laravel::Error::msg)?;
        console.success("Dusk scaffolding installed successfully.");
        console.info("Downloading ChromeDriver binaries...");
        ChromeDriverCommand {
            version: None,
            all: false,
            detect: false,
            proxy: self.proxy,
            ssl_no_verify: self.ssl_no_verify,
        }
        .install(console)
        .await
    }
}

/// Install the ChromeDriver binary, into `laravel-dusk` in the user's cache directory.
#[derive(clap::Parser)]
#[command(name = "dusk:chrome-driver")]
pub struct ChromeDriverCommand {
    /// The ChromeDriver version, or Chrome's major version, such as 120. The latest stable when
    /// left out.
    version: Option<String>,
    /// Install a ChromeDriver binary for every OS.
    #[arg(long)]
    all: bool,
    /// Detect the installed Chrome / Chromium version.
    #[arg(long)]
    detect: bool,
    /// The proxy to download the binary through (example: "tcp://127.0.0.1:9000").
    #[arg(long)]
    proxy: Option<String>,
    /// Bypass SSL certificate verification when installing through a proxy.
    #[arg(long)]
    ssl_no_verify: bool,
}

impl ChromeDriverCommand {
    async fn install(self, console: &mut Console) -> laravel::Result<u8> {
        let downloader =
            chrome_driver::Downloader::new(self.proxy.as_deref(), self.ssl_no_verify).map_err(laravel::Error::msg)?;
        let mut requested = self.version.clone();
        if self.detect {
            requested = chrome_driver::detect_chrome_version(os::id()).await;
            if requested.is_none() {
                console.error("Chrome version could not be detected.");
            }
        }
        let version = downloader
            .version(requested.as_deref())
            .await
            .map_err(laravel::Error::msg)?;
        let directory = crate::chrome::install_dir();
        let current = os::id();
        for os in os::ALL {
            if !(self.all || os == current) {
                continue;
            }
            if self.all && os == "linux-arm" && os::compare_versions(&version, "153.0").is_lt() {
                continue;
            }
            downloader
                .install(&version, os, &directory)
                .await
                .map_err(laravel::Error::msg)?;
        }
        console.success(format!(
            "ChromeDriver {} successfully installed for version {version}.",
            if self.all { "binaries" } else { "binary" }
        ));
        console.info(format!("Installed in `{}`.", directory.display()));
        Ok(0)
    }
}

#[laravel::console::command]
impl ChromeDriverCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        self.install(console).await
    }
}

/// Create a test in `tests/browser` for `name`, and add it to `main.rs`. Returns its path.
///
/// # Errors
///
/// Fails for an invalid name, or when the file exists.
pub fn make_test(base: &Path, name: &str) -> Result<PathBuf, String> {
    let (_, module) = stubs::names(name)?;
    let tests = base.join(TESTS_DIR);
    let path = tests.join(format!("{module}.rs"));
    stubs::create(&path, &stubs::test(&format!("{module}_works")))?;
    stubs::add_line(&tests.join("main.rs"), &format!("mod {module};"))?;
    Ok(path)
}

/// Create a page or component in `tests/browser/{dir}` for `name`, and add it to the directory's
/// `mod.rs`. Returns its path.
///
/// # Errors
///
/// Fails for an invalid name, or when the file exists.
pub fn make_part(base: &Path, dir: &str, name: &str, stub: fn(&str) -> String) -> Result<PathBuf, String> {
    let (type_name, module) = stubs::names(name)?;
    let dir = base.join(TESTS_DIR).join(dir);
    let path = dir.join(format!("{module}.rs"));
    stubs::create(&path, &stub(&type_name))?;
    stubs::add_line(&dir.join("mod.rs"), &format!("pub mod {module};"))?;
    stubs::add_line(
        &dir.join("mod.rs"),
        &format!("#[allow(unused_imports)] pub use {module}::{type_name};"),
    )?;
    Ok(path)
}

fn relative(path: &Path) -> String {
    path.strip_prefix(base_path()).unwrap_or(path).display().to_string()
}

/// Create a new Dusk test.
#[derive(clap::Parser)]
#[command(name = "dusk:make")]
pub struct MakeCommand {
    /// The name of the test, such as LoginTest.
    name: String,
}

#[laravel::console::command]
impl MakeCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let path = make_test(&base_path(), &self.name).map_err(laravel::Error::msg)?;
        console.success(format!("Test [{}] created successfully.", relative(&path)));
        Ok(0)
    }
}

/// Create a new Dusk page.
#[derive(clap::Parser)]
#[command(name = "dusk:page")]
pub struct PageCommand {
    /// The name of the page, such as LoginPage.
    name: String,
}

#[laravel::console::command]
impl PageCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let path = make_part(&base_path(), "pages", &self.name, stubs::page).map_err(laravel::Error::msg)?;
        console.success(format!("Page [{}] created successfully.", relative(&path)));
        Ok(0)
    }
}

/// Create a new Dusk component.
#[derive(clap::Parser)]
#[command(name = "dusk:component")]
pub struct ComponentCommand {
    /// The name of the component, such as DatePicker.
    name: String,
}

#[laravel::console::command]
impl ComponentCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let path = make_part(&base_path(), "components", &self.name, stubs::component).map_err(laravel::Error::msg)?;
        console.success(format!("Component [{}] created successfully.", relative(&path)));
        Ok(0)
    }
}

/// Purge Dusk's debugging files: failure screenshots, console logs, and page sources.
#[derive(clap::Parser)]
#[command(name = "dusk:purge")]
pub struct PurgeCommand;

#[laravel::console::command]
impl PurgeCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let base = base_path();
        for (dir, pattern) in DEBUGGING_FILES {
            match purge_files(&base.join(dir), pattern) {
                Some(_) => console.info(format!("Purged \"{pattern}\" from [{dir}].")),
                None => console.debug(format!("Unable to purge missing directory [{dir}].")),
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_tests_are_read_from_output() {
        let output =
            "running 3 tests\ntest logs_in ... ok\ntest pages::shows ... FAILED\ntest a ... FAILED\n\nfailures:\n";
        assert_eq!(failed_tests(output), ["pages::shows", "a"]);
    }

    #[test]
    fn env_files_parse() {
        let vars = parse_env("# comment\nAPP_URL=http://localhost:8000\nexport A=\"x y\"\nB='z' \nC=d # note\n\nbad");
        assert_eq!(
            vars,
            [
                ("APP_URL".into(), "http://localhost:8000".into()),
                ("A".into(), "x y".into()),
                ("B".into(), "z".into()),
                ("C".into(), "d".into())
            ]
        );
    }

    #[test]
    fn the_environment_specific_dusk_file_wins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env.dusk"), "A=dusk\n").unwrap();
        assert_eq!(dusk_env(dir.path(), "local"), [("A".into(), "dusk".into())]);
        std::fs::write(dir.path().join(".env.dusk.local"), "A=local\n").unwrap();
        assert_eq!(dusk_env(dir.path(), "local"), [("A".into(), "local".into())]);
        assert!(dusk_env(&dir.path().join("missing"), "local").is_empty());
    }

    #[test]
    fn debugging_files_are_purged() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["failure-a.png", "kept.png", ".gitignore"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        assert_eq!(purge_files(dir.path(), "failure-*"), Some(1));
        assert!(dir.path().join("kept.png").exists());
        assert_eq!(purge_files(&dir.path().join("missing"), "*"), None);
    }

    #[test]
    fn install_scaffolds_the_browser_tests() {
        let dir = tempfile::tempdir().unwrap();
        let created = scaffold(dir.path()).unwrap();
        assert_eq!(created.len(), 4);
        let tests = dir.path().join(TESTS_DIR);
        assert_eq!(
            std::fs::read_to_string(tests.join("screenshots/.gitignore")).unwrap(),
            "*\n!.gitignore\n"
        );
        assert!(
            std::fs::read_to_string(tests.join("pages/home_page.rs"))
                .unwrap()
                .contains("pub struct HomePage;")
        );
        assert!(scaffold(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn generators_write_and_register_files() {
        let dir = tempfile::tempdir().unwrap();
        scaffold(dir.path()).unwrap();
        let tests = dir.path().join(TESTS_DIR);

        let test = make_test(dir.path(), "LoginTest").unwrap();
        assert_eq!(test, tests.join("login_test.rs"));
        assert!(
            std::fs::read_to_string(tests.join("main.rs"))
                .unwrap()
                .contains("mod login_test;")
        );
        assert!(
            std::fs::read_to_string(&test)
                .unwrap()
                .contains("async fn login_test_works")
        );
        assert!(make_test(dir.path(), "LoginTest").is_err());

        make_part(dir.path(), "pages", "Login", stubs::page).unwrap();
        let pages = std::fs::read_to_string(tests.join("pages/mod.rs")).unwrap();
        assert!(pages.contains("pub mod login;") && pages.contains("pub use login::Login;"));

        let component = make_part(dir.path(), "components", "DatePicker", stubs::component).unwrap();
        assert!(
            std::fs::read_to_string(component)
                .unwrap()
                .contains("impl Component for DatePicker")
        );
    }
}
