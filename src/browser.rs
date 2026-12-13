//! The browser, and the chains of steps it runs, after `Laravel\Dusk\Browser`.

use std::fmt;
use std::future::{Future, IntoFuture};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use serde_json::Value;

use crate::page::{Component, Page};
use crate::resolver::Resolver;
use crate::server::Links;
use crate::webdriver::{Session, WebDriverError};

/// Why a step failed: an assertion that didn't hold, or a WebDriver command that failed. The
/// message is Dusk's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure(pub String);

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

impl From<WebDriverError> for Failure {
    fn from(error: WebDriverError) -> Self {
        Self(error.to_string())
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self(message.to_owned())
    }
}

/// The result of a step.
pub type StepResult<T = ()> = Result<T, Failure>;

/// Fail with `message` unless `condition` holds.
pub(crate) fn ensure(condition: bool, message: impl FnOnce() -> String) -> StepResult {
    if condition { Ok(()) } else { Err(Failure(message())) }
}

/// The screen sizes `responsive_screenshots` takes, after `Browser::$responsiveScreenSizes`.
pub const RESPONSIVE_SCREEN_SIZES: [(&str, i64, i64); 6] = [
    ("xs", 360, 640),
    ("sm", 640, 360),
    ("md", 768, 1024),
    ("lg", 1024, 768),
    ("xl", 1280, 1024),
    ("2xl", 1536, 864),
];

/// `step`, given up on after 30 seconds, for the failure captures, which mustn't hang a test.
async fn timeout(step: impl Future<Output = StepResult>) -> StepResult {
    tokio::time::timeout(std::time::Duration::from_secs(30), step)
        .await
        .unwrap_or_else(|_| Err(Failure("the browser stopped answering".into())))
}

/// What every browser of one [`Dusk`](crate::Dusk) shares.
pub(crate) struct Shared {
    pub(crate) links: Arc<Links>,
    pub(crate) screenshots: PathBuf,
    pub(crate) console: PathBuf,
    pub(crate) source: PathBuf,
    pub(crate) wait_seconds: AtomicU64,
    pub(crate) pause_before_waiting: bool,
    pub(crate) attribute: String,
    pub(crate) ignore_console_messages: Vec<String>,
    pub(crate) user: Option<String>,
    pub(crate) encrypter: Option<laravel::crypt::Encrypter>,
    pub(crate) auth_path: String,
    pub(crate) auth_domain: Option<String>,
    pub(crate) test_name: String,
    pub(crate) browsers: Mutex<Vec<Weak<Inner>>>,
    pub(crate) captured: AtomicBool,
}

impl Shared {
    /// Every browser that's still open, in the order they opened.
    pub(crate) fn browsers(&self) -> Vec<Browser> {
        self.browsers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(Weak::upgrade)
            .map(Browser::from_inner)
            .collect()
    }

    /// Take the failure screenshots, sources, and console logs of every browser, once.
    pub(crate) async fn capture_failures(&self) {
        if self.captured.swap(true, Ordering::SeqCst) {
            return;
        }
        for browser in self.browsers() {
            let name = format!("{}-{}", self.test_name, browser.inner.index);
            if browser.inner.fit_on_failure.load(Ordering::SeqCst) {
                let _ = timeout(browser.fit_content_now()).await;
            }
            let _ = timeout(browser.save_screenshot(&format!("failure-{name}"))).await;
            if browser.inner.made_source_assertion.load(Ordering::SeqCst) {
                let _ = timeout(browser.save_source(&name)).await;
            }
            let _ = timeout(browser.save_console_log(&name)).await;
        }
    }

    /// Store the console logs of every browser.
    pub(crate) async fn store_console_logs(&self) {
        for browser in self.browsers() {
            let name = format!("{}-{}", self.test_name, browser.inner.index);
            let _ = browser.save_console_log(&name).await;
        }
    }
}

pub(crate) struct Inner {
    pub(crate) session: Session,
    pub(crate) index: usize,
    pub(crate) shared: Arc<Shared>,
    pub(crate) fit_on_failure: AtomicBool,
    pub(crate) made_source_assertion: AtomicBool,
}

/// The selector, page, and component a browser works within.
#[derive(Clone, Default)]
pub(crate) struct Scope {
    pub(crate) resolver: Resolver,
    pub(crate) page: Option<Arc<dyn Page>>,
    pub(crate) component: Option<Arc<dyn Component>>,
}

/// A browser: one Chrome session, and the selector it works within.
///
/// Clone it freely: clones drive the same session. Methods that act on the page or assert
/// something return a chain of [`Steps`] to await. Methods that read something, such as
/// [`text`](Self::text), are async and return what they read:
///
/// ```no_run
/// # async fn test(browser: dusk::Browser) {
/// browser
///     .visit("/login")
///     .type_("email", "taylor@laravel.com")
///     .type_("password", "password")
///     .press("Log in")
///     .assert_path_is("/home")
///     .await;
///
/// let name = browser.text("@user-name").await;
/// # }
/// ```
///
/// When a step fails, the browser takes a screenshot of every browser in the test, stores their
/// console logs, and panics with Dusk's message.
#[derive(Clone)]
pub struct Browser {
    pub(crate) inner: Arc<Inner>,
    pub(crate) scope: Arc<Mutex<Scope>>,
}

impl fmt::Debug for Browser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Browser")
            .field("session", &self.inner.session.id())
            .field("prefix", &self.resolver().prefix)
            .finish_non_exhaustive()
    }
}

impl Browser {
    pub(crate) fn new(session: Session, index: usize, shared: Arc<Shared>) -> Self {
        let mut resolver = Resolver::default();
        resolver.attribute.clone_from(&shared.attribute);
        let inner = Arc::new(Inner {
            session,
            index,
            shared: Arc::clone(&shared),
            fit_on_failure: AtomicBool::new(true),
            made_source_assertion: AtomicBool::new(false),
        });
        shared
            .browsers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::downgrade(&inner));
        Self {
            inner,
            scope: Arc::new(Mutex::new(Scope {
                resolver,
                page: None,
                component: None,
            })),
        }
    }

    fn from_inner(inner: Arc<Inner>) -> Self {
        let mut resolver = Resolver::default();
        resolver.attribute.clone_from(&inner.shared.attribute);
        Self {
            inner,
            scope: Arc::new(Mutex::new(Scope {
                resolver,
                ..Scope::default()
            })),
        }
    }

    /// A new chain of steps for this browser.
    pub fn steps(&self) -> Steps {
        Steps::new(self.clone())
    }

    /// The WebDriver session, for commands this crate doesn't wrap.
    #[must_use]
    pub fn session(&self) -> &Session {
        &self.inner.session
    }

    /// The resolver this browser finds elements with.
    #[must_use]
    pub fn resolver(&self) -> Resolver {
        self.scope
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .resolver
            .clone()
    }

    pub(crate) fn scope(&self) -> Scope {
        self.scope.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn set_scope(&self, change: impl FnOnce(&mut Scope)) {
        change(&mut self.scope.lock().unwrap_or_else(PoisonError::into_inner));
    }

    pub(crate) fn shared(&self) -> &Shared {
        &self.inner.shared
    }

    /// The full selector for `selector`, inside this browser's prefix.
    #[must_use]
    pub fn format(&self, selector: &str) -> String {
        self.resolver().format(selector)
    }

    /// The default number of seconds waits wait.
    #[must_use]
    pub fn default_wait_seconds(&self) -> u64 {
        self.shared().wait_seconds.load(Ordering::SeqCst)
    }

    /// A browser on the same session, inside `prefix`, with the current page's shortcuts.
    pub(crate) fn child(&self, prefix: String) -> Self {
        let scope = self.scope();
        let mut resolver = Resolver::new(prefix);
        resolver.attribute = scope.resolver.attribute.clone();
        if let Some(page) = &scope.page {
            resolver.elements = page_elements(page.as_ref());
        }
        Self {
            inner: Arc::clone(&self.inner),
            scope: Arc::new(Mutex::new(Scope {
                resolver,
                page: scope.page,
                component: None,
            })),
        }
    }

    /// Fail the test with `failure`: capture every browser's failure screenshot, then panic.
    pub(crate) async fn fail(&self, failure: Failure) -> ! {
        self.shared().capture_failures().await;
        panic!("{failure}");
    }

    /// The value of `result`, or else fail the test.
    pub(crate) async fn or_fail<T>(&self, result: StepResult<T>) -> T {
        match result {
            Ok(value) => value,
            Err(failure) => self.fail(failure).await,
        }
    }

    fn artifact(dir: &Path, name: &str, extension: &str) -> std::io::Result<PathBuf> {
        let path = dir.join(format!("{name}.{extension}"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(path)
    }

    pub(crate) async fn save_screenshot(&self, name: &str) -> StepResult {
        let png = self.session().screenshot().await?;
        let path = Self::artifact(&self.shared().screenshots, name, "png").map_err(|e| Failure(e.to_string()))?;
        std::fs::write(path, png).map_err(|e| Failure(e.to_string()))
    }

    pub(crate) async fn save_source(&self, name: &str) -> StepResult {
        let source = self.session().source().await?;
        if !source.is_empty() {
            let path = Self::artifact(&self.shared().source, name, "txt").map_err(|e| Failure(e.to_string()))?;
            std::fs::write(path, source).map_err(|e| Failure(e.to_string()))?;
        }
        Ok(())
    }

    pub(crate) async fn save_console_log(&self, name: &str) -> StepResult {
        if !matches!(self.session().browser_name(), "chrome" | "phantomjs" | "") {
            return Ok(());
        }
        let ignored = &self.shared().ignore_console_messages;
        let console: Vec<Value> = self
            .session()
            .log("browser")
            .await?
            .into_iter()
            .filter(|entry| {
                let message = entry.get("message").and_then(Value::as_str).unwrap_or_default();
                !ignored.iter().any(|ignore| message.contains(ignore.as_str()))
            })
            .collect();
        if !console.is_empty() {
            let path = Self::artifact(&self.shared().console, name, "log").map_err(|e| Failure(e.to_string()))?;
            let json = serde_json::to_string_pretty(&console).map_err(|e| Failure(e.to_string()))?;
            std::fs::write(path, json).map_err(|e| Failure(e.to_string()))?;
        }
        Ok(())
    }

    pub(crate) async fn fit_content_now(&self) -> StepResult {
        let session = self.session();
        session.switch_to_frame(None).await?;
        let html = session.find(crate::webdriver::Locator::TagName, "html").await?;
        let (_, _, width, height) = html.rect().await?;
        // Unlike Dusk, the window only grows: Chrome stops taking screenshots of a window shrunk
        // below its smallest size, such as to a short page's height.
        let (_, _, window_width, window_height) = session.window_rect().await?;
        let (width, height) = ((width as i64).max(window_width), (height as i64).max(window_height));
        if width > 0 && height > 0 && (width, height) != (window_width, window_height) {
            session.set_window_rect(None, None, Some(width), Some(height)).await?;
        }
        Ok(())
    }
}

/// A page's shortcuts: its site's, then its own.
pub(crate) fn page_elements(page: &dyn Page) -> Vec<(String, String)> {
    let mut elements = page.site_elements();
    elements.extend(page.elements());
    elements
}

type BoxFuture = Pin<Box<dyn Future<Output = StepResult> + Send>>;
type Step = Box<dyn FnOnce(Browser) -> BoxFuture + Send>;

/// A chain of browser steps, which run in order when awaited.
///
/// Every step method takes the chain and returns it, so steps read like Dusk's fluent calls.
/// Awaiting the chain runs each step. When one fails, the rest don't run: the browser captures
/// the failure screenshots and console logs, and the test panics with the step's message.
#[must_use = "steps do nothing until the chain is awaited"]
pub struct Steps {
    browser: Browser,
    steps: Vec<Step>,
}

impl fmt::Debug for Steps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Steps")
            .field("browser", &self.browser)
            .field("steps", &self.steps.len())
            .finish()
    }
}

impl Steps {
    /// An empty chain for `browser`.
    pub fn new(browser: Browser) -> Self {
        Self {
            browser,
            steps: Vec::new(),
        }
    }

    /// The browser the chain runs on.
    #[must_use]
    pub fn browser(&self) -> &Browser {
        &self.browser
    }

    /// Add a step of your own: an async function of the browser that fails with a [`Failure`].
    pub fn step<F, Fut>(mut self, step: F) -> Self
    where
        F: FnOnce(Browser) -> Fut + Send + 'static,
        Fut: Future<Output = StepResult> + Send + 'static,
    {
        self.steps.push(Box::new(move |browser| Box::pin(step(browser))));
        self
    }

    /// Run every step, returning the first failure without capturing anything.
    ///
    /// # Errors
    ///
    /// Returns the failure of the first step that fails.
    pub async fn try_run(self) -> StepResult {
        let browser = self.browser;
        for step in self.steps {
            step(browser.clone()).await?;
        }
        Ok(())
    }
}

impl IntoFuture for Steps {
    type Output = ();
    type IntoFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let browser = self.browser.clone();
            if let Err(failure) = self.try_run().await {
                browser.fail(failure).await;
            }
        })
    }
}

/// Generate a method on [`Browser`] that starts a chain with the [`Steps`] method of the same name.
macro_rules! forward {
    ($( $name:ident ( $($arg:ident : $ty:ty),* ); )*) => {
        impl Browser {
            $(
                #[doc = concat!("Start a chain with [`Steps::", stringify!($name), "`].")]
                pub fn $name(&self, $($arg: $ty),*) -> Steps {
                    self.steps().$name($($arg),*)
                }
            )*
        }
    };
}

pub(crate) use forward;
