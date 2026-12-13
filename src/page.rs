//! Pages and components, after `Laravel\Dusk\Page` and `Laravel\Dusk\Component`.

use crate::Steps;

/// A page of the application, with its URL, a check that the browser is on it, and shortcuts for
/// its selectors.
///
/// ```
/// use dusk::{Page, Steps};
///
/// pub struct Login;
///
/// impl Page for Login {
///     fn url(&self) -> String {
///         "/login".into()
///     }
///
///     fn assert(&self, browser: Steps) -> Steps {
///         browser.assert_path_is(self.url())
///     }
///
///     fn elements(&self) -> Vec<(String, String)> {
///         vec![("@email".into(), "input[name=email]".into())]
///     }
/// }
///
/// impl Login {
///     /// An action of the page, which Dusk calls through the browser: chain it with `tap`.
///     pub fn log_in(browser: Steps, email: &str) -> Steps {
///         browser.type_("@email", email).press("Log in")
///     }
/// }
/// ```
///
/// Visit it with [`visit_page`](Steps::visit_page), or say the browser arrived on it with
/// [`on`](Steps::on). Either runs [`assert`](Self::assert), then makes the shortcuts available.
pub trait Page: Send + Sync + 'static {
    /// The page's URL, a path or a full URL.
    fn url(&self) -> String;

    /// Check that the browser is on the page.
    fn assert(&self, browser: Steps) -> Steps {
        browser
    }

    /// The page's selector shortcuts, such as `("@email", "input[name=email]")`.
    fn elements(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Shortcuts every page of the site shares, which Dusk's base `Page` class defines.
    fn site_elements(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// A part of a page that appears in many places, such as a date picker, with the selector it's
/// inside and shortcuts for selectors within it.
///
/// Work within it with [`within_component`](Steps::within_component), or get a browser scoped to
/// it with [`component`](crate::Browser::component).
pub trait Component: Send + Sync + 'static {
    /// The selector the component is inside.
    fn selector(&self) -> String;

    /// Check that the page has the component.
    fn assert(&self, browser: Steps) -> Steps {
        browser
    }

    /// The component's selector shortcuts.
    fn elements(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}
