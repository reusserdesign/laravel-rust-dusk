# Dusk for Laravel for Rust

Browser testing for [Laravel for Rust](https://github.com/laravel/rust-framework), after [Laravel Dusk](https://github.com/laravel/dusk): a fluent browser API that drives a real Chrome through ChromeDriver, with pages, components, multiple browsers, login helpers, screenshots and console logs on failure, and the `dusk` commands.

It speaks the [W3C WebDriver protocol](https://www.w3.org/TR/webdriver2/) to ChromeDriver over HTTP itself, so it needs no Selenium or browser-automation crate. A test serves its own application on a free port, so the browser and the test share one database transaction, clock, and set of fakes: what the browser saves, the test can assert, and the users a test creates, the browser can log in as.

## Install

```toml
[dependencies]
laravel-rust-dusk = "0.3"
```

The crate is `laravel-rust-dusk`, and its library is `dusk`, so code uses `dusk::...`.

Register the provider, for your user provider, such as `model::Users<User>`. It adds the login routes outside production and the commands:

```rust
laravel::Application::configure().with_providers(|providers| {
    providers.add(dusk::DuskServiceProvider::<laravel::model::Users<User>>::new());
});
```

Then scaffold the browser tests and download ChromeDriver:

```shell
laravel dusk:install
```

`dusk:install` writes `tests/browser/main.rs` (the `browser` test target, with an example test), `tests/browser/pages`, `tests/browser/components`, and the git-ignored `screenshots`, `console`, and `source` directories, then installs the ChromeDriver for the latest stable Chrome. Use `laravel dusk:chrome-driver --detect` to install the one for your Chrome instead.

## Usage

```rust
use laravel::testing::prelude::*;

#[laravel::test]
async fn users_can_log_in(app: Application) -> laravel::Result<()> {
    let Some(dusk) = dusk::Dusk::serve(&app).await else { return Ok(()) };
    let user = User::factory().create().await?;

    dusk.browse(|browser| async move {
        browser
            .visit("/login")
            .type_("email", &user.email)
            .type_("password", "password")
            .press("Log in")
            .assert_path_is("/home")
            .assert_see(format!("Welcome, {}", user.name))
            .await;
    })
    .await;

    Ok(())
}
```

`Dusk::serve` serves the test's application and opens Chrome. When ChromeDriver or Chrome isn't available, it prints why and returns `None`, so the test skips itself; set `DUSK_REQUIRE_BROWSER=1` (as CI should) to fail instead.

A `Browser`'s methods that act or assert return a chain of `Steps`, which run in order when awaited. Methods that read something return it:

```rust
let name = browser.text("@user-name").await;
let value = browser.value("#email").await;
let title = browser.script("return document.title").await;
```

When a step fails, every browser of the test takes a screenshot into `tests/browser/screenshots/failure-{test}-{n}.png`, their console logs go into `tests/browser/console`, the page source goes into `tests/browser/source` when the test made a source assertion, and the test panics with Dusk's message, such as `Did not see expected text [Welcome] within element [body].`

### Selectors

Selectors resolve as Dusk resolves them. `@name` finds `[dusk="name"]` (change the attribute with `DuskBuilder::selector_html_attribute`), `#id` finds an element anywhere, and fields are found by name, so `type_("email", ...)` finds `input[name=email]`. Buttons are found by selector, name, value, or text.

```rust
browser
    .within(".modal", |modal| modal.type_("name", "Taylor").press("Save"))
    .when_available("@toast", |toast| toast.assert_see("Saved"))
    .await;
```

### Pages and components

```rust
use dusk::{Page, Steps};

pub struct Login;

impl Page for Login {
    fn url(&self) -> String {
        "/login".into()
    }

    fn assert(&self, browser: Steps) -> Steps {
        browser.assert_path_is(self.url())
    }

    fn elements(&self) -> Vec<(String, String)> {
        vec![("@email".into(), "input[name=email]".into())]
    }
}

impl Login {
    pub fn log_in(browser: Steps, email: &str) -> Steps {
        browser.type_("@email", email).type_("password", "password").press("Log in")
    }
}

browser.visit_page(Login).tap(|b| Login::log_in(b, "taylor@laravel.com")).await;
```

Components implement `Component` (`selector`, `assert`, `elements`) and are used with `within_component(component, |b| ...)` or `browser.component(component).await`. Generate both with `dusk:page` and `dusk:component`.

### Multiple browsers

```rust
dusk.browse2(|first, second| async move {
    first.login_as(1).visit("/chat").await;
    second.login_as(2).visit("/chat").type_("message", "Hey Taylor").press("Send").await;
    first.wait_for_text("Hey Taylor").assert_see("Hey Taylor").await;
})
.await;
```

`browse_n(count, |browsers| ...)` opens more, and `dusk.browser().await` returns the primary browser, then a new one on each later call.

### Logging in

```rust
browser.login_as(user.id).visit("/home").assert_authenticated_as(&user).await;
browser.login_as("taylor@laravel.com").await;
browser.logout().assert_guest().await;
```

These use the routes `DuskServiceProvider` adds, `/_dusk/login/{userId}`, `/_dusk/logout`, and `/_dusk/user`.

### Available methods

Every method of Dusk's `Browser` is here, in snake case:

- Navigation and the window: `visit`, `visit_route`, `visit_page`, `blank`, `on`, `on_without_assert`, `refresh`, `back`, `forward`, `maximize`, `resize`, `fit_content`, `disable_fit_on_failure`, `enable_fit_on_failure`, `move_to`, `scroll_into_view`, `scroll_to`, `within_frame`, `within`, `with`, `within_component`, `component`, `elsewhere`, `elsewhere_when_available`, `pause`, `pause_if`, `pause_unless`, `tap`, `then`, `dump`, `quit`.
- Screenshots and logs: `screenshot`, `responsive_screenshots`, `screenshot_element`, `store_console_log`, `store_source`.
- Elements: `click_link`, `value`, `set_value`, `text`, `attribute`, `keys` (with `{enter}`-style names and `dusk::chord`), `type_`, `type_slowly`, `append`, `append_slowly`, `clear`, `select`, `select_many`, `select_random`, `radio`, `check`, `uncheck`, `attach`, `press`, `press_and_wait_for`, `drag`, `drag_up`, `drag_down`, `drag_left`, `drag_right`, `drag_offset`, `accept_dialog`, `type_in_dialog`, `dismiss_dialog`, `element`, `elements`.
- Mouse and keyboard: `click`, `click_at_point`, `click_at_xpath`, `click_and_hold`, `click_when_enabled`, `click_when_visible`, `double_click`, `right_click`, `control_click`, `mouseover`, `move_mouse`, `release_mouse`, `with_keyboard`.
- Cookies and JavaScript: `cookie`, `plain_cookie`, `set_cookie`, `set_plain_cookie`, `add_cookie`, `delete_cookie`, `script`, `scripts`. Encrypted cookies use the application's `APP_KEY` and Laravel's cookie value prefix.
- Assertions: `assert_title`, `assert_title_contains`, `assert_see`, `assert_dont_see`, `assert_see_in`, `assert_dont_see_in`, `assert_see_anything_in`, `assert_see_nothing_in`, `assert_count`, `assert_script`, `assert_source_has`, `assert_source_missing`, `assert_see_link`, `assert_dont_see_link`, `assert_input_value`, `assert_input_value_is_not`, `assert_input_present`, `assert_input_missing`, `assert_checked`, `assert_not_checked`, `assert_indeterminate`, `assert_radio_selected`, `assert_radio_not_selected`, `assert_selected`, `assert_not_selected`, `assert_select_has_options`, `assert_select_missing_options`, `assert_select_has_option`, `assert_select_missing_option`, `assert_value`, `assert_value_is_not`, `assert_attribute`, `assert_attribute_missing`, `assert_attribute_contains`, `assert_attribute_doesnt_contain`, `assert_aria_attribute`, `assert_data_attribute`, `assert_visible`, `assert_present`, `assert_not_present`, `assert_missing`, `assert_dialog_opened`, `assert_enabled`, `assert_disabled`, `assert_button_enabled`, `assert_button_disabled`, `assert_focused`, `assert_not_focused`, `assert_authenticated`, `assert_guest`, `assert_authenticated_as`, the cookie assertions, and the Vue assertions `assert_vue`, `assert_vue_is_not`, `assert_vue_contains`, `assert_vue_doesnt_contain`.
- URL assertions: `assert_url_is`, `assert_scheme_is`, `assert_scheme_is_not`, `assert_host_is`, `assert_host_is_not`, `assert_port_is`, `assert_port_is_not`, `assert_path_begins_with`, `assert_path_ends_with`, `assert_path_contains`, `assert_path_is`, `assert_path_is_not`, `assert_route_is`, `assert_query_string_has`, `assert_query_string_has_value`, `assert_query_string_missing`, `assert_fragment_is`, `assert_fragment_begins_with`, `assert_fragment_is_not`.
- Waiting: `wait_for`, `wait_until_present`, `wait_until_missing`, `wait_until_missing_text`, `wait_for_text`, `wait_for_text_in`, `wait_for_attribute_in`, `wait_for_link`, `wait_for_input`, `wait_for_location`, `wait_for_route`, `wait_until_enabled`, `wait_until_disabled`, `wait_until`, `wait_until_vue`, `wait_until_vue_is_not`, `wait_for_dialog`, `wait_for_reload`, `click_and_wait_for_reload`, `wait_for_event`, `wait_using`, `when_available`. Waits wait up to 5 seconds; change it with `wait_seconds(n)` in a chain or `DuskBuilder::wait_seconds`.

Where Dusk takes an optional case-insensitive flag or value, there's a second method, such as `assert_see_ignoring_case` or `check_value(field, value)`.

## Commands

| Command | |
| --- | --- |
| `dusk [--browse] [-- ARGS]` | Purge the last run's failure files, then run `cargo test --test browser`, with the variables of `.env.dusk.{APP_ENV}` or `.env.dusk`. Arguments after `--` go to the test binary, such as a test's name. `--browse` shows Chrome. |
| `dusk:fails` | Run the tests that failed in the last `dusk` run, one at a time, stopping at the first failure |
| `dusk:install [--proxy=] [--ssl-no-verify]` | Scaffold `tests/browser` and install ChromeDriver |
| `dusk:chrome-driver [version] [--all] [--detect] [--proxy=] [--ssl-no-verify]` | Install ChromeDriver: the latest stable, a Chrome major version such as `120`, or an exact version. `--all` installs it for every OS, `--detect` for the installed Chrome. |
| `dusk:make Name` | A test in `tests/browser`, added to `main.rs` |
| `dusk:page Name` | A page in `tests/browser/pages` |
| `dusk:component Name` | A component in `tests/browser/components` |
| `dusk:purge` | Delete failure screenshots, console logs, and page sources |

ChromeDriver installs into `laravel-dusk` in your user cache directory (`~/Library/Caches` on macOS, `~/.cache` on Linux, `%LocalAppData%` on Windows), as `chromedriver-{os}`, with Dusk's OS names.

## Configuration

| Variable | |
| --- | --- |
| `DUSK_DRIVER_URL` | A WebDriver server to use, such as Selenium, instead of starting ChromeDriver |
| `DUSK_CHROMEDRIVER` | The ChromeDriver binary to start. Otherwise the one `dusk:chrome-driver` installed, then `chromedriver` on the `PATH`, then `$CHROMEWEBDRIVER/chromedriver`. |
| `DUSK_CHROME_BINARY` | The Chrome binary, when not the installed Chrome |
| `DUSK_CHROME_ARGS` | More arguments for Chrome, separated by spaces, such as `--no-sandbox` |
| `DUSK_HEADLESS_DISABLED` | Show Chrome's window. `dusk --browse` sets it. |
| `DUSK_START_MAXIMIZED` | Start maximized instead of at 1920×1080 |
| `DUSK_REQUIRE_BROWSER` | Fail, instead of skipping, when ChromeDriver or Chrome isn't available |
| `DUSK_APP_URL` | Test an application served elsewhere instead of the test's own |
| `DUSK_PATH`, `DUSK_DOMAIN` | The login routes' prefix (`_dusk`) and domain |

`Dusk::builder()` sets the same things in code: `.app(&app)`, `.base_url(..)`, `.driver_url(..)`, `.chromedriver(..)`, `.options(ChromeOptions { .. })`, `.wait_seconds(..)`, `.pause_before_waiting(..)`, `.selector_html_attribute(..)`, `.user(id)` for `login()`, and `.artifacts(dir)`.

## Testing

```shell
cargo test --all-features
```

The WebDriver protocol, the steps, and `dusk:chrome-driver` are tested against fake servers, so they run anywhere. The browser tests in `tests/browser.rs` drive a real Chrome and skip themselves without one; CI installs Chrome and ChromeDriver and sets `DUSK_REQUIRE_BROWSER`, so they always run there. To run them locally, install ChromeDriver for your Chrome:

```shell
DUSK_INSTALL_DIR=~/Library/Caches/laravel-dusk cargo test --test chrome_driver -- --ignored
```

## Differences from Laravel Dusk

- Tests are Rust tests, run by `cargo test --test browser`, not PHPUnit or Pest. Failing tests are remembered from `cargo test`'s output, and `dusk:fails` reruns them one at a time.
- The browser visits the test's own application, served on a free port, instead of `APP_URL`, so tests share its database transaction and need no `DatabaseMigrations`. Links to `APP_URL`, such as from `laravel::url::route`, and redirects to it, reach the served application. `DUSK_APP_URL` or `DuskBuilder::base_url` tests another server instead.
- Steps are lazy chains: nothing runs until `.await`. `type` is `type_` and `move` is `move_to`, since those are Rust keywords.
- Waits take no seconds argument: set `wait_seconds(n)` in the chain, or use `wait_using`.
- `visit_route`, `assert_route_is`, and `wait_for_route` take a link from `laravel::url::route`, since Laravel for Rust finds routes by their handlers, not their names.
- Page and component actions are plain functions of `Steps`, chained with `tap`, instead of methods Dusk forwards through `__call`. There are no macros on `Browser`; add a trait of your own to `Steps`.
- `clickLink`, `seeLink`, and `scrollTo` use plain JavaScript; there's no bundled jQuery.
- Laravel for Rust has one session guard, so the login routes accept a guard segment and ignore it.
- `dusk` passes the variables of `.env.dusk` to the test process instead of swapping `.env`.
- `dd`, `tinker`, and `stop` aren't ported: they're PHP debugging helpers. Use `dump`, `pause`, or `then` with your debugger.
- Before a failure screenshot, the window grows to fit the page but never shrinks, since Chrome stops taking screenshots of a window shrunk below its smallest size.
- `dusk:page` and `dusk:component` take a plain name, not a nested path.

## License

MIT. See [LICENSE](LICENSE).
