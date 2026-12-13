//! Browser testing for Laravel for Rust, after [Laravel Dusk](https://github.com/laravel/dusk).
//!
//! Dusk drives a real Chrome through ChromeDriver, speaking the W3C WebDriver protocol over HTTP.
//! A test serves its own [`Application`](laravel::Application) on a free port, so the browser and
//! the test share one database transaction, clock, and set of fakes:
//!
//! ```no_run
//! use laravel::testing::prelude::*;
//!
//! #[laravel::test]
//! async fn users_can_log_in(app: Application) {
//!     let Some(dusk) = dusk::Dusk::serve(&app).await else { return };
//!
//!     dusk.browse(|browser| async move {
//!         browser
//!             .visit("/login")
//!             .type_("email", "taylor@laravel.com")
//!             .type_("password", "password")
//!             .press("Log in")
//!             .assert_path_is("/home")
//!             .await;
//!     })
//!     .await;
//! }
//! ```
//!
//! A [`Browser`]'s methods that act or assert return a chain of [`Steps`], which run when awaited.
//! When a step fails, every browser of the test takes a screenshot into
//! `tests/browser/screenshots`, their console logs go into `tests/browser/console`, and the test
//! panics with Dusk's message.
//!
//! [`DuskServiceProvider`] adds the routes that [`login_as`](Steps::login_as) uses, outside
//! production, and the `dusk` commands.

mod assertions;
mod base64;
mod browser;
pub mod chrome;
pub mod console;
mod dusk;
mod interactions;
pub mod keys;
mod navigation;
pub mod os;
mod page;
mod provider;
pub mod resolver;
mod server;
mod waits;
pub mod webdriver;

pub use browser::{Browser, Failure, RESPONSIVE_SCREEN_SIZES, StepResult, Steps};
pub use dusk::{Dusk, DuskBuilder};
pub use interactions::Keyboard;
pub use keys::chord;
pub use page::{Component, Page};
pub use provider::DuskServiceProvider;
pub use waits::wait_using;

/// Install the TLS crypto provider reqwest needs, as Laravel for Rust does, unless one is
/// installed already.
#[allow(deprecated, reason = "the framework installs the same provider")]
pub(crate) fn install_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}
