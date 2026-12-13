//! Dusk in a real Chrome, against the application in `support`. Each test skips itself when
//! ChromeDriver or Chrome isn't available, unless `DUSK_REQUIRE_BROWSER` is set.

mod support;

use std::path::PathBuf;

use dusk::{Component, Dusk, Page, Steps};
use laravel::model::create;
use laravel::testing::prelude::*;

use crate::support::User;

fn artifacts() -> PathBuf {
    std::env::temp_dir().join("laravel-rust-dusk-tests")
}

async fn start(app: &Application) -> Option<Dusk> {
    Dusk::builder().app(app).artifacts(artifacts()).start().await
}

#[laravel::test(app = support::create)]
async fn pages_can_be_visited_and_asserted(app: Application) {
    let Some(dusk) = start(&app).await else { return };

    dusk.browse(|browser| async move {
        browser
            .visit("/")
            .assert_title("Home")
            .assert_title_contains("Ho")
            .assert_see("Welcome")
            .assert_see_ignoring_case("WELCOME")
            .assert_dont_see("Goodbye")
            .assert_see_in("@greeting", "Taylor")
            .assert_dont_see_in("@greeting", "Otwell")
            .assert_see_anything_in("h1")
            .assert_path_is("/")
            .assert_url_is("http://127.0.0.1:*/")
            .assert_scheme_is("http")
            .assert_host_is("127.0.0.1")
            .assert_count(".items li", 3)
            .assert_present("#secret")
            .assert_missing("#secret")
            .assert_not_present("#nowhere")
            .assert_visible("h1")
            .assert_see_link("Go to the form")
            .assert_dont_see_link("Hidden link")
            .assert_source_has("<h1>Welcome</h1>")
            .assert_script("document.title === 'Home'")
            .assert_script_is("1 + 1", 2)
            .click_link("Go to the form")
            .assert_path_is("/form")
            .assert_title("Form")
            .back()
            .assert_path_is("/")
            .forward()
            .assert_path_is("/form")
            .refresh()
            .assert_path_is("/form")
            .await;

        assert_eq!(browser.text("button[name=later]").await, "Later");
    })
    .await;
}

#[laravel::test(app = support::create)]
async fn forms_can_be_filled_and_submitted(app: Application) {
    let Some(dusk) = start(&app).await else { return };
    let avatar = std::env::temp_dir().join("dusk-avatar.txt");
    std::fs::write(&avatar, "avatar").unwrap();

    dusk.browse(|browser| async move {
        browser
            .visit("/form")
            .assert_input_value("email", "old@example.com")
            .type_("name", "Taylor")
            .append("name", " Otwell")
            .type_("#email", "taylor@laravel.com")
            .type_slowly_with_pause("bio", "Hi!", 10)
            .select("plan", "pro")
            .select_many("tags[]", ["rust", "go"])
            .radio("size", "large")
            .check("terms")
            .uncheck("news")
            .attach("avatar", &avatar)
            .assert_input_value("name", "Taylor Otwell")
            .assert_input_value_is_not("name", "Taylor")
            .assert_input_present("bio")
            .assert_input_missing("missing")
            .assert_selected("plan", "pro")
            .assert_not_selected("plan", "free")
            .assert_select_has_options("plan", ["free", "pro"])
            .assert_select_missing_option("plan", "enterprise")
            .assert_radio_selected("size", "large")
            .assert_radio_not_selected("size", "small")
            .assert_checked("terms")
            .assert_not_checked("news")
            .assert_indeterminate("#mixed")
            .assert_value("#email", "taylor@laravel.com")
            .assert_attribute("textarea", "name", "bio")
            .assert_attribute_contains("form", "enctype", "urlencoded")
            .assert_attribute_doesnt_contain("form", "action", "login")
            .assert_attribute_missing("form", "target")
            .assert_enabled("name")
            .assert_disabled("locked")
            .assert_button_disabled("Later")
            .assert_button_enabled("Save profile")
            .await;

        assert_eq!(browser.value("#email").await, "taylor@laravel.com");
        assert_eq!(browser.input_value("bio").await, "Hi!");
        assert!(browser.selected("tags[]", "go").await);
        assert_eq!(
            browser.attribute("select[name=plan]", "name").await.as_deref(),
            Some("plan")
        );

        browser
            .press("Save profile")
            .assert_title("Submitted")
            .assert_see_in("#submitted", "name=Taylor Otwell")
            .assert_see("email=taylor@laravel.com")
            .assert_see("plan=pro")
            .assert_see("tags[]=rust")
            .assert_see("tags[]=go")
            .assert_see("size=large")
            .assert_see("terms=yes")
            .assert_dont_see("news=weekly")
            .assert_see("avatar=dusk-avatar.txt")
            .await;
    })
    .await;
}

#[laravel::test(app = support::create)]
async fn waits_wait_for_the_page(app: Application) {
    let Some(dusk) = start(&app).await else { return };

    dusk.browse(|browser| async move {
        browser
            .visit("/")
            .click("@reveal")
            .wait_for("#later")
            .wait_for_text("Arrived later")
            .wait_for_text_in("#later", "later")
            .wait_until_present("#later")
            .click("@remove")
            .wait_until_missing("@greeting")
            .wait_until_missing_text("Hello, Taylor")
            .click("@flag")
            .wait_until("window.flag === 'raised'")
            .wait_for_link("Go to the form")
            .wait_for_attribute_in("#later", "id", "later")
            .click("@go")
            .wait_for_location("/form")
            .wait_for_input("bio")
            .await;

        browser
            .visit("/")
            .click_and_wait_for_reload("@reload")
            .wait_for_reload(|b| b.click("@reload"))
            .when_available(".card", |card| card.assert_see("Card title"))
            .await;
    })
    .await;
}

#[laravel::test(app = support::create)]
async fn dialogs_keyboards_and_mice_work(app: Application) {
    let Some(dusk) = start(&app).await else { return };

    dusk.browse(|browser| async move {
        browser
            .visit("/interactions")
            .click("#alert")
            .wait_for_dialog()
            .assert_dialog_opened("Hello there")
            .accept_dialog()
            .click("#confirm")
            .dismiss_dialog()
            .click("#prompt")
            .type_in_dialog("Taylor")
            .accept_dialog()
            .assert_see_in("#log", "no;name=Taylor;")
            .keys("#keys", ["a", "{enter}"])
            .keys("#keys", [dusk::chord(["{shift}", "b"])])
            .assert_see_in("#log", "a;Enter;")
            .assert_see_in("#log", "Shift+shift;B+shift;")
            .click("#focus-me")
            .assert_focused("#focus-me")
            .assert_not_focused("#keys")
            .double_click("#double")
            .right_click("#context")
            .mouseover("#hover")
            .assert_see_in("#log", "double;context;hover;")
            .drag_right("#drag", 30)
            .assert_see_in("#log", "moved 30,0;")
            .click_at_xpath("//button[@id='xpath']")
            .assert_see_in("#log", "xpath;")
            .within_frame("#frame", |frame| {
                frame.assert_see("Inside the frame").type_("framed", "x")
            })
            .assert_dont_see("Inside the frame")
            .press_and_wait_for("#slow")
            .assert_button_enabled("#slow")
            .set_value("#value-target", "after")
            .assert_value("#value-target", "after")
            .click("#event")
            .wait_for_event("ready", "document")
            .await;

        browser
            .click("#focus-me")
            .with_keyboard(|keys| keys.type_(["hi"]).press("{shift}").type_(["x"]).release("{shift}"))
            .assert_input_value("#focus-me", "hiX")
            .await;
    })
    .await;
}

struct HomePage;

impl Page for HomePage {
    fn url(&self) -> String {
        "/".into()
    }

    fn assert(&self, browser: Steps) -> Steps {
        browser.assert_path_is(self.url())
    }

    fn elements(&self) -> Vec<(String, String)> {
        vec![("@heading".into(), "h1".into())]
    }

    fn site_elements(&self) -> Vec<(String, String)> {
        vec![("@nav".into(), "nav.main".into())]
    }
}

impl HomePage {
    fn reveal(browser: Steps) -> Steps {
        browser.click("@reveal").wait_for("#later")
    }
}

struct Card;

impl Component for Card {
    fn selector(&self) -> String {
        ".card".into()
    }

    fn assert(&self, browser: Steps) -> Steps {
        browser.assert_visible(self.selector())
    }

    fn elements(&self) -> Vec<(String, String)> {
        vec![("@title".into(), ".title".into())]
    }
}

#[laravel::test(app = support::create)]
async fn pages_components_and_scopes_shorten_selectors(app: Application) {
    let Some(dusk) = start(&app).await else { return };

    dusk.browse(|browser| async move {
        browser
            .visit_page(HomePage)
            .assert_see_in("@heading", "Welcome")
            .assert_see_in("@nav", "Go to the form")
            .tap(HomePage::reveal)
            .within(".card", |card| {
                card.assert_see("Card title")
                    .assert_dont_see("Other title")
                    .elsewhere(".other", |other| other.assert_see("Other title"))
            })
            .within_component(Card, |card| {
                card.assert_see_in("@title", "Card title").press("Card button")
            })
            .await;

        let card = browser.component(Card).await;
        assert_eq!(card.text("@title").await, "Card title");
        assert_eq!(card.format("@title"), "body .card .title");
    })
    .await;
}

#[laravel::test(app = support::create)]
async fn browsers_log_in_as_the_tests_users(app: Application) -> laravel::Result<()> {
    let Some(dusk) = start(&app).await else { return Ok(()) };
    let user = create!(User {
        name: "Taylor",
        email: "taylor@laravel.com",
        password: "secret"
    })
    .await?;

    dusk.browse(|browser| async move {
        browser
            .visit("/dashboard")
            .assert_see("Hello, guest")
            .assert_guest()
            .login_as_user(&user)
            .visit("/dashboard")
            .assert_see("Hello, Taylor")
            .assert_authenticated()
            .assert_authenticated_as(&user)
            .assert_path_is("/dashboard")
            .logout()
            .assert_guest()
            .login_as("taylor@laravel.com")
            .visit("/dashboard")
            .assert_see("Hello, Taylor")
            .await;
    })
    .await;

    Ok(())
}

#[laravel::test(app = support::create)]
async fn cookies_are_encrypted_as_the_application_encrypts_them(app: Application) {
    let Some(dusk) = start(&app).await else { return };

    dusk.browse(|browser| async move {
        browser
            .visit("/cookie")
            .assert_has_cookie("flavor")
            .assert_cookie_value("flavor", "chocolate")
            .set_cookie("theme", "dark")
            .assert_cookie_value("theme", "dark")
            .set_plain_cookie("plain", "value")
            .assert_has_plain_cookie("plain")
            .assert_plain_cookie_value("plain", "value")
            .delete_cookie("plain")
            .assert_plain_cookie_missing("plain")
            .assert_cookie_missing("nothing")
            .await;

        assert_eq!(browser.cookie("flavor").await.as_deref(), Some("chocolate"));
        assert_ne!(browser.plain_cookie("flavor").await.as_deref(), Some("chocolate"));
    })
    .await;
}

#[laravel::test(app = support::create)]
async fn links_to_app_url_reach_the_served_application(app: Application) {
    let Some(dusk) = start(&app).await else { return };
    let link = app.scope(async || laravel::url::to("/form")).await;
    assert!(link.starts_with("https://dusk.test"));

    dusk.browse(|browser| async move {
        browser
            .visit(link)
            .assert_title("Form")
            .visit("/redirect")
            .assert_path_is("/form")
            .assert_host_is("127.0.0.1")
            .visit("/?tags[]=a&tags[]=b&page=2")
            .assert_query_string_has("page")
            .assert_query_string_has_value("page", "2")
            .assert_query_string_has_value("tags", "a,b")
            .assert_query_string_missing("missing")
            .click("@fragment")
            .assert_fragment_is("section-2")
            .assert_fragment_begins_with("section")
            .assert_fragment_is_not("top")
            .await;
    })
    .await;
}

#[laravel::test(app = support::create)]
async fn screenshots_and_logs_are_stored(app: Application) {
    let Some(dusk) = start(&app).await else { return };
    let dir = artifacts();

    dusk.browse(|browser| async move {
        browser
            .visit("/")
            .screenshot("dusk-home")
            .screenshot_element("h1", "dusk-heading")
            .click("@log")
            .store_console_log("dusk-console")
            .store_source("dusk-source")
            .resize(800, 600)
            .await;
    })
    .await;

    assert!(dir.join("screenshots/dusk-home.png").is_file());
    assert!(dir.join("screenshots/dusk-heading.png").is_file());
    assert!(
        std::fs::read_to_string(dir.join("console/dusk-console.log"))
            .unwrap()
            .contains("logged from the page")
    );
    assert!(
        std::fs::read_to_string(dir.join("source/dusk-source.txt"))
            .unwrap()
            .contains("Welcome")
    );
}

#[laravel::test(app = support::create)]
async fn failures_capture_a_screenshot_of_every_browser(app: Application) {
    use futures_util::FutureExt as _;

    let Some(dusk) = start(&app).await else { return };
    let result = std::panic::AssertUnwindSafe(dusk.browse2(|first, second| async move {
        first.visit("/").await;
        second.visit("/form").await;
        first.assert_see("Nowhere to be seen").await;
    }))
    .catch_unwind()
    .await;

    let panic = result.expect_err("the assertion fails");
    assert_eq!(
        panic.downcast_ref::<String>().map(String::as_str),
        Some("Did not see expected text [Nowhere to be seen] within element [body].")
    );
    let name = "failures_capture_a_screenshot_of_every_browser";
    for index in 0..2 {
        let screenshot = artifacts().join(format!("screenshots/failure-{name}-{index}.png"));
        assert!(screenshot.is_file(), "{} is missing", screenshot.display());
    }
}

#[laravel::test(app = support::create)]
async fn two_browsers_are_two_sessions(app: Application) -> laravel::Result<()> {
    let Some(dusk) = start(&app).await else { return Ok(()) };
    let user = create!(User {
        name: "Abigail",
        email: "abigail@laravel.com",
        password: "secret"
    })
    .await?;
    let id = user.id;

    dusk.browse2(|first, second| async move {
        first
            .login_as(id)
            .visit("/dashboard")
            .assert_see("Hello, Abigail")
            .await;
        second.visit("/dashboard").assert_see("Hello, guest").await;
    })
    .await;

    Ok(())
}
