//! Opening browsers for a test, after Dusk's `TestCase`, `ProvidesBrowser`, and
//! `SupportsChrome`.

use std::future::Future;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::FutureExt as _;
use laravel::Application;

use crate::browser::{Browser, Shared};
use crate::chrome::{ChromeDriver, ChromeOptions, chrome_missing, env_flag, find_chromedriver};
use crate::server::{Links, Server};
use crate::webdriver::WebDriver;

/// Configures a [`Dusk`] before it starts. Start with [`Dusk::builder`].
#[derive(Debug, Clone)]
#[must_use = "a builder does nothing until `.start()` is awaited"]
pub struct DuskBuilder {
    app: Option<Application>,
    base_url: Option<String>,
    driver_url: Option<String>,
    chromedriver: Option<PathBuf>,
    options: ChromeOptions,
    wait_seconds: u64,
    pause_before_waiting: bool,
    attribute: String,
    user: Option<String>,
    artifacts: Option<PathBuf>,
    auth_path: String,
    auth_domain: Option<String>,
}

impl DuskBuilder {
    /// Serve `app`, the test's application, for the browsers. They share its database
    /// transaction, clock, and fakes with the test.
    pub fn app(mut self, app: &Application) -> Self {
        self.app = Some(app.clone());
        self
    }

    /// Send the browsers to an application served elsewhere, such as `http://localhost:8000`,
    /// instead of the test's own. `DUSK_APP_URL` sets it too.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = Some(url.into());
        self
    }

    /// Use the WebDriver server at `url`, such as a Selenium grid, instead of starting
    /// ChromeDriver. `DUSK_DRIVER_URL` sets it too.
    pub fn driver_url(mut self, url: impl Into<String>) -> Self {
        self.driver_url = Some(url.into());
        self
    }

    /// Start this ChromeDriver binary, as Dusk's `useChromedriver` does. `DUSK_CHROMEDRIVER` sets
    /// it too.
    pub fn chromedriver(mut self, path: impl Into<PathBuf>) -> Self {
        self.chromedriver = Some(path.into());
        self
    }

    /// Chrome's options, which the environment sets by default.
    pub fn options(mut self, options: ChromeOptions) -> Self {
        self.options = options;
        self
    }

    /// The seconds waits wait by default, 5 unless set, as Dusk's `Browser::$waitSeconds`.
    pub const fn wait_seconds(mut self, seconds: u64) -> Self {
        self.wait_seconds = seconds;
        self
    }

    /// Whether waits pause before they first check, as Dusk's `Browser::$pauseBeforeWaiting`.
    pub const fn pause_before_waiting(mut self, pause: bool) -> Self {
        self.pause_before_waiting = pause;
        self
    }

    /// The attribute `@name` selectors match, `dusk` unless set, as Dusk's
    /// `Dusk::selectorHtmlAttribute`.
    pub fn selector_html_attribute(mut self, attribute: impl Into<String>) -> Self {
        self.attribute = attribute.into();
        self
    }

    /// The user [`login`](crate::Steps::login) logs in as, by ID or email address, as Dusk's
    /// `user` method of the test case.
    pub fn user(mut self, id: impl std::fmt::Display) -> Self {
        self.user = Some(id.to_string());
        self
    }

    /// The directory that holds `screenshots`, `console`, and `source`, `tests/browser` unless
    /// set.
    pub fn artifacts(mut self, dir: impl Into<PathBuf>) -> Self {
        self.artifacts = Some(dir.into());
        self
    }

    /// Open the browsers. Returns `None`, after printing why, when ChromeDriver or Chrome isn't
    /// available, so a test can skip itself. With `DUSK_REQUIRE_BROWSER` set, it panics instead.
    ///
    /// # Panics
    ///
    /// Panics when the application can't be served, or a session can't start for another reason.
    pub async fn start(self) -> Option<Dusk> {
        crate::install_crypto_provider();
        let (driver, chromedriver) = match self.driver_url.clone().or_else(|| env("DUSK_DRIVER_URL")) {
            Some(url) => {
                let driver = WebDriver::new(url);
                if !driver.ready().await {
                    return skip(&format!("the WebDriver server at {} isn't running.", driver.url()));
                }
                (driver, None)
            }
            None => {
                let Some(binary) = self.chromedriver.clone().or_else(find_chromedriver) else {
                    return skip(
                        "ChromeDriver wasn't found. Install it with the dusk:chrome-driver command, or set DUSK_CHROMEDRIVER or DUSK_DRIVER_URL.",
                    );
                };
                match ChromeDriver::start(&binary, &[]).await {
                    Ok(process) => (WebDriver::new(process.url()), Some(process)),
                    Err(message) => return skip(&message),
                }
            }
        };

        let session = match driver.new_session(self.options.capabilities()).await {
            Ok(session) => session,
            Err(error) if chrome_missing(&error.message) => {
                return skip(&format!("Chrome couldn't start: {error}"));
            }
            Err(error) => panic!("Chrome couldn't start: {error}"),
        };

        let (server, links, encrypter, base_path) = match &self.app {
            Some(app) if self.base_url.is_none() => {
                let server = Server::start(app).await.unwrap_or_else(|error| panic!("{error}"));
                let links = Arc::clone(&server.links);
                let encrypter = app.encrypter().ok().cloned();
                (Some(server), links, encrypter, app.config().app.base_path.clone())
            }
            app => {
                let url = self
                    .base_url
                    .clone()
                    .or_else(|| env("DUSK_APP_URL"))
                    .or_else(|| env("APP_URL"))
                    .unwrap_or_else(|| "http://localhost".into());
                let encrypter = app.as_ref().and_then(|app| app.encrypter().ok().cloned());
                (None, Arc::new(Links::new(url, None)), encrypter, PathBuf::from("."))
            }
        };

        let artifacts = self
            .artifacts
            .clone()
            .unwrap_or_else(|| base_path.join("tests/browser"));
        let shared = Arc::new(Shared {
            links,
            screenshots: artifacts.join("screenshots"),
            console: artifacts.join("console"),
            source: artifacts.join("source"),
            wait_seconds: AtomicU64::new(self.wait_seconds),
            pause_before_waiting: self.pause_before_waiting,
            attribute: self.attribute.clone(),
            ignore_console_messages: vec!["favicon.ico".into()],
            user: self.user.clone(),
            encrypter,
            auth_path: self.auth_path.clone(),
            auth_domain: self.auth_domain.clone(),
            test_name: test_name(),
            browsers: Mutex::default(),
            captured: AtomicBool::new(false),
        });
        let primary = Browser::new(session, 0, Arc::clone(&shared));

        Some(Dusk {
            harness: Arc::new(Harness {
                driver,
                options: self.options,
                shared,
                browsers: Mutex::new(vec![primary]),
                handed_out: AtomicBool::new(false),
                server,
                _chromedriver: chromedriver,
            }),
        })
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn skip<T>(reason: &str) -> Option<T> {
    assert!(
        !env_flag("DUSK_REQUIRE_BROWSER"),
        "DUSK_REQUIRE_BROWSER is set, but {reason}"
    );
    eprintln!("skipped: {reason}");
    None
}

/// The test's name, from its thread, as a file name: `::` becomes `_`, and only the last 140
/// characters stay, as Dusk's `getCallerName`.
pub(crate) fn test_name() -> String {
    let name = std::thread::current()
        .name()
        .filter(|name| *name != "main")
        .unwrap_or("dusk")
        .replace("::", "_")
        .replace(['/', '\\', ' '], "_");
    let characters: Vec<char> = name.chars().collect();
    characters[characters.len().saturating_sub(140)..].iter().collect()
}

struct Harness {
    driver: WebDriver,
    options: ChromeOptions,
    shared: Arc<Shared>,
    browsers: Mutex<Vec<Browser>>,
    handed_out: AtomicBool,
    server: Option<Server>,
    _chromedriver: Option<ChromeDriver>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        // Async code can't run here, so each session ends with a plain HTTP request, before
        // ChromeDriver itself stops...
        let browsers = std::mem::take(&mut *self.browsers.lock().unwrap_or_else(PoisonError::into_inner));
        for browser in browsers {
            delete_session(self.driver.url(), browser.session().id());
        }
        drop(self.server.take());
    }
}

/// End a session with a blocking HTTP request.
fn delete_session(driver_url: &str, id: &str) {
    let Ok(url) = url::Url::parse(driver_url) else { return };
    let Some(host) = url.host_str() else { return };
    let port = url.port_or_known_default().unwrap_or(80);
    let Ok(mut stream) = TcpStream::connect((host, port)) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let path = format!("{}/session/{id}", url.path().trim_end_matches('/'));
    let request =
        format!("DELETE {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_ok() {
        // Read the answer's headers and body, without waiting for the server to close the
        // connection...
        let mut answer = Vec::new();
        let mut buffer = [0; 4096];
        while let Ok(read) = stream.read(&mut buffer) {
            if read == 0 {
                break;
            }
            answer.extend_from_slice(&buffer[..read]);
            let text = String::from_utf8_lossy(&answer);
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().to_owned())
                    })
                    .and_then(|v| v.parse::<usize>().ok());
                if length.is_none_or(|length| body.len() >= length) {
                    break;
                }
            }
        }
    }
}

/// The browsers of one test, and the application they visit.
///
/// ```no_run
/// use laravel::testing::prelude::*;
///
/// #[laravel::test]
/// async fn the_welcome_page_greets_visitors(app: Application) {
///     let Some(dusk) = dusk::Dusk::serve(&app).await else { return };
///
///     dusk.browse(|browser| async move {
///         browser.visit("/").assert_see("Laravel").await;
///     })
///     .await;
/// }
/// ```
///
/// When ChromeDriver or Chrome isn't available, [`serve`](Self::serve) prints why and returns
/// `None`, so the test skips itself. Dropping the `Dusk` closes its browsers.
#[derive(Clone)]
pub struct Dusk {
    harness: Arc<Harness>,
}

impl std::fmt::Debug for Dusk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dusk")
            .field("url", &self.url())
            .field("driver", &self.harness.driver.url())
            .finish_non_exhaustive()
    }
}

impl Dusk {
    /// A builder, with the defaults Dusk uses.
    pub fn builder() -> DuskBuilder {
        DuskBuilder {
            app: None,
            base_url: None,
            driver_url: None,
            chromedriver: None,
            options: ChromeOptions::from_env(),
            wait_seconds: 5,
            pause_before_waiting: true,
            attribute: "dusk".into(),
            user: None,
            artifacts: None,
            auth_path: env("DUSK_PATH").unwrap_or_else(|| "_dusk".into()),
            auth_domain: env("DUSK_DOMAIN"),
        }
    }

    /// Serve `app` and open a browser for it, or return `None` when ChromeDriver or Chrome isn't
    /// available. See [`DuskBuilder::start`].
    pub async fn serve(app: &Application) -> Option<Self> {
        Self::builder().app(app).start().await
    }

    /// Open a browser for the application at `url`, served elsewhere.
    pub async fn external(url: impl Into<String>) -> Option<Self> {
        Self::builder().base_url(url).start().await
    }

    /// Where the browsers reach the application, such as `http://127.0.0.1:53124`.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.harness.shared.links.url
    }

    /// A browser: the first call returns the one [`serve`](Self::serve) opened, and each later
    /// call opens another, as for a second user.
    ///
    /// # Panics
    ///
    /// Panics when another browser can't start.
    pub async fn browser(&self) -> Browser {
        if !self.harness.handed_out.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return self.primary();
        }
        self.open().await
    }

    fn primary(&self) -> Browser {
        self.harness.browsers.lock().unwrap_or_else(PoisonError::into_inner)[0].clone()
    }

    async fn open(&self) -> Browser {
        let session = self
            .harness
            .driver
            .new_session(self.harness.options.capabilities())
            .await
            .unwrap_or_else(|error| panic!("Chrome couldn't start: {error}"));
        let mut browsers = self.harness.browsers.lock().unwrap_or_else(PoisonError::into_inner);
        let browser = Browser::new(session, browsers.len(), Arc::clone(&self.harness.shared));
        browsers.push(browser.clone());
        browser
    }

    /// Run `callback` with the primary browser, as Dusk's `browse` with one argument.
    ///
    /// When the callback panics, from a failed step or your own assertion, every browser takes a
    /// failure screenshot first. The console logs are stored either way.
    pub async fn browse<F, Fut>(&self, callback: F)
    where
        F: FnOnce(Browser) -> Fut,
        Fut: Future<Output = ()>,
    {
        let browser = self.primary();
        self.run(callback(browser)).await;
    }

    /// Run `callback` with two browsers, such as for two users chatting.
    pub async fn browse2<F, Fut>(&self, callback: F)
    where
        F: FnOnce(Browser, Browser) -> Fut,
        Fut: Future<Output = ()>,
    {
        let browsers = self.browsers(2).await;
        self.run(callback(browsers[0].clone(), browsers[1].clone())).await;
    }

    /// Run `callback` with `count` browsers.
    pub async fn browse_n<F, Fut>(&self, count: usize, callback: F)
    where
        F: FnOnce(Vec<Browser>) -> Fut,
        Fut: Future<Output = ()>,
    {
        let browsers = self.browsers(count).await;
        self.run(callback(browsers)).await;
    }

    async fn browsers(&self, count: usize) -> Vec<Browser> {
        let mut browsers = vec![self.primary()];
        while browsers.len() < count {
            browsers.push(self.open().await);
        }
        browsers
    }

    async fn run(&self, future: impl Future<Output = ()>) {
        let result = AssertUnwindSafe(future).catch_unwind().await;
        if result.is_err() {
            self.harness.shared.capture_failures().await;
        }
        self.harness.shared.store_console_logs().await;
        self.close_all_but_primary().await;
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    async fn close_all_but_primary(&self) {
        let extra: Vec<Browser> = {
            let mut browsers = self.harness.browsers.lock().unwrap_or_else(PoisonError::into_inner);
            browsers.drain(1..).collect()
        };
        for browser in extra {
            browser.quit().await;
        }
    }

    /// Close every browser.
    pub async fn close_all(&self) {
        let all: Vec<Browser> =
            std::mem::take(&mut *self.harness.browsers.lock().unwrap_or_else(PoisonError::into_inner));
        for browser in all {
            browser.quit().await;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_names_come_from_the_thread() {
        let name = std::thread::Builder::new()
            .name("browser::logging_in::works".into())
            .spawn(super::test_name)
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(name, "browser_logging_in_works");

        let long = std::thread::Builder::new()
            .name("x".repeat(200))
            .spawn(super::test_name)
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(long.len(), 140);
    }
}
