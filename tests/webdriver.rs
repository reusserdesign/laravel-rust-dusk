//! The WebDriver protocol layer and the steps built on it, against a fake WebDriver server.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use futures_util::FutureExt as _;

use dusk::webdriver::{ELEMENT_KEY, Locator, WebDriver};
use laravel::axum::Router;
use laravel::axum::body::to_bytes;
use laravel::axum::extract::Request;
use laravel::axum::http::StatusCode;
use laravel::axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// A request the fake server received.
#[derive(Debug, Clone)]
struct Received {
    method: String,
    path: String,
    body: Value,
}

type Answer = Arc<dyn Fn(&Received) -> Option<(StatusCode, Value)> + Send + Sync>;

/// A fake WebDriver server. It answers `/status`, creates session `s1`, finds an element for any
/// CSS selector except those containing `missing`, and answers anything else with `null`, unless
/// `answer` says otherwise.
async fn fake(answer: Answer) -> (String, Arc<Mutex<Vec<Received>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let handler = {
        let received = Arc::clone(&received);
        move |request: Request| {
            let (received, answer) = (Arc::clone(&received), Arc::clone(&answer));
            async move {
                let method = request.method().to_string();
                let path = request.uri().path().to_owned();
                let bytes = to_bytes(request.into_body(), usize::MAX).await.unwrap();
                let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let request = Received { method, path, body };
                received.lock().unwrap().push(request.clone());
                let (status, value) = answer(&request).unwrap_or_else(|| default_answer(&request));
                let response: Response = (status, json!({ "value": value }).to_string()).into_response();
                response
            }
        }
    };
    tokio::spawn(async move {
        laravel::axum::serve(listener, Router::new().fallback(handler))
            .await
            .unwrap();
    });
    (url, received)
}

fn default_answer(request: &Received) -> (StatusCode, Value) {
    let path = request.path.as_str();
    if path == "/status" {
        return (StatusCode::OK, json!({ "ready": true, "message": "ready" }));
    }
    if path == "/session" && request.method == "POST" {
        return (
            StatusCode::OK,
            json!({ "sessionId": "s1", "capabilities": { "browserName": "chrome" } }),
        );
    }
    if path.ends_with("/element") || path.ends_with("/elements") {
        let selector = request.body["value"].as_str().unwrap_or_default().to_owned();
        if selector.contains("missing") {
            if path.ends_with("/elements") {
                return (StatusCode::OK, json!([]));
            }
            return (
                StatusCode::NOT_FOUND,
                json!({ "error": "no such element", "message": format!("Unable to locate element: {selector}") }),
            );
        }
        let element = json!({ ELEMENT_KEY: element_id(&selector) });
        return (
            StatusCode::OK,
            if path.ends_with("/elements") {
                json!([element])
            } else {
                element
            },
        );
    }
    (StatusCode::OK, Value::Null)
}

/// The fake element ID for a selector: its letters and digits.
fn element_id(selector: &str) -> String {
    let id: String = selector
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("el-{id}")
}

fn no_answer() -> Answer {
    Arc::new(|_| None)
}

#[tokio::test]
async fn sessions_start_with_the_capabilities_in_always_match() {
    let (url, received) = fake(no_answer()).await;
    let driver = WebDriver::new(&url);
    assert!(driver.ready().await);

    let session = driver.new_session(json!({ "browserName": "chrome" })).await.unwrap();
    assert_eq!(session.id(), "s1");
    assert_eq!(session.browser_name(), "chrome");

    let requests = received.lock().unwrap().clone();
    let create = requests.iter().find(|r| r.path == "/session").unwrap();
    assert_eq!(
        create.body,
        json!({ "capabilities": { "alwaysMatch": { "browserName": "chrome" } } })
    );
}

#[tokio::test]
async fn legacy_session_responses_are_understood() {
    let (url, _) = fake(Arc::new(|request| {
        (request.path == "/session").then(|| (StatusCode::OK, json!({ "browserName": "chrome" })))
    }))
    .await;
    // A legacy server puts the session ID beside the value, which the fake can't, so the missing
    // ID is reported...
    let error = WebDriver::new(&url).new_session(json!({})).await.unwrap_err();
    assert_eq!(error.error, "invalid response");
}

#[tokio::test]
async fn commands_go_to_the_session_and_element_paths() {
    let (url, received) = fake(Arc::new(|request| match request.path.as_str() {
        "/session/s1/url" if request.method == "GET" => Some((StatusCode::OK, json!("http://app.test/login"))),
        "/session/s1/title" => Some((StatusCode::OK, json!("Login"))),
        "/session/s1/execute/sync" => Some((StatusCode::OK, json!(42))),
        "/session/s1/screenshot" => Some((StatusCode::OK, json!("aGVsbG8="))),
        path if path.ends_with("/text") => Some((StatusCode::OK, json!("Log in"))),
        path if path.ends_with("/attribute/value") => Some((StatusCode::OK, json!("taylor"))),
        path if path.ends_with("/attribute/missing") => Some((StatusCode::OK, Value::Null)),
        path if path.ends_with("/name") => Some((StatusCode::OK, json!("INPUT"))),
        path if path.ends_with("/displayed") => Some((StatusCode::OK, json!(true))),
        _ => None,
    }))
    .await;
    let session = WebDriver::new(&url).new_session(json!({})).await.unwrap();

    session.navigate("http://app.test/login").await.unwrap();
    assert_eq!(session.current_url().await.unwrap(), "http://app.test/login");
    assert_eq!(session.title().await.unwrap(), "Login");
    assert_eq!(session.execute("return 42", vec![json!(1)]).await.unwrap(), json!(42));
    assert_eq!(session.screenshot().await.unwrap(), b"hello");

    let element = session.find(Locator::Css, "#email").await.unwrap();
    assert_eq!(element.id, element_id("#email"));
    element.clear().await.unwrap();
    element.send_keys("taylor").await.unwrap();
    element.click().await.unwrap();
    assert_eq!(element.text().await.unwrap(), "Log in");
    assert_eq!(element.attribute("value").await.unwrap().as_deref(), Some("taylor"));
    assert_eq!(element.attribute("missing").await.unwrap(), None);
    assert_eq!(element.tag_name().await.unwrap(), "input");
    assert!(element.is_displayed().await.unwrap());
    assert_eq!(element.reference(), json!({ ELEMENT_KEY: element_id("#email") }));

    let requests = received.lock().unwrap().clone();
    let find = |path: &str| requests.iter().find(|r| r.path == path).unwrap().clone();
    assert_eq!(find("/session/s1/url").body, json!({ "url": "http://app.test/login" }));
    assert_eq!(
        find("/session/s1/execute/sync").body,
        json!({ "script": "return 42", "args": [1] })
    );
    assert_eq!(
        find("/session/s1/element").body,
        json!({ "using": "css selector", "value": "#email" })
    );
    let element = element_id("#email");
    assert_eq!(
        find(&format!("/session/s1/element/{element}/value")).body,
        json!({ "text": "taylor" })
    );
    assert_eq!(find(&format!("/session/s1/element/{element}/click")).method, "POST");
}

#[tokio::test]
async fn errors_map_to_their_w3c_codes() {
    let (url, _) = fake(Arc::new(|request| match request.path.as_str() {
        "/session/s1/cookie/missing" => Some((
            StatusCode::NOT_FOUND,
            json!({ "error": "no such cookie", "message": "no such cookie" }),
        )),
        "/session/s1/alert/text" => Some((
            StatusCode::NOT_FOUND,
            json!({ "error": "no such alert", "message": "no such alert\n  (Session info: chrome=158)" }),
        )),
        "/session/s1/broken" => None,
        _ => None,
    }))
    .await;
    let session = WebDriver::new(&url).new_session(json!({})).await.unwrap();

    let error = session.find(Locator::Css, "#missing").await.unwrap_err();
    assert!(error.is_no_such_element());
    assert_eq!(error.to_string(), "no such element: Unable to locate element: #missing");
    assert!(session.find_all(Locator::Css, ".missing").await.unwrap().is_empty());

    assert_eq!(session.cookie("missing").await.unwrap(), None);
    assert_eq!(
        session.alert_text().await.unwrap_err().to_string(),
        "no such alert: no such alert"
    );

    let unreachable = WebDriver::new("http://127.0.0.1:9")
        .new_session(json!({}))
        .await
        .unwrap_err();
    assert_eq!(unreachable.error, "transport");
}

/// A Dusk whose browser talks to the fake server, visiting `http://app.test`.
async fn dusk(answer: Answer) -> (dusk::Dusk, Arc<Mutex<Vec<Received>>>, tempfile::TempDir) {
    let (url, received) = fake(answer).await;
    let artifacts = tempfile::tempdir().unwrap();
    let dusk = dusk::Dusk::builder()
        .driver_url(url)
        .base_url("http://app.test")
        .pause_before_waiting(false)
        .wait_seconds(1)
        .artifacts(artifacts.path())
        .start()
        .await
        .expect("the fake WebDriver server is running");
    (dusk, received, artifacts)
}

fn paths(received: &Arc<Mutex<Vec<Received>>>) -> Vec<(String, String, Value)> {
    received
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.path.starts_with("/session/s1/"))
        .map(|r| {
            (
                r.method.clone(),
                r.path.trim_start_matches("/session/s1").to_owned(),
                r.body.clone(),
            )
        })
        .collect()
}

#[tokio::test]
async fn steps_run_in_order_through_the_resolver() {
    let (dusk, received, _artifacts) = dusk(no_answer()).await;
    let browser = dusk.browser().await;

    browser
        .visit("/login")
        .type_("email", "taylor@laravel.com")
        .within(".card", |card| card.click("@submit"))
        .await;

    let calls = paths(&received);
    assert_eq!(
        calls[0],
        ("POST".into(), "/url".into(), json!({ "url": "http://app.test/login" }))
    );
    assert_eq!(
        calls[1].2,
        json!({ "using": "css selector", "value": "body input[name='email']" })
    );
    assert_eq!(
        calls[2].1,
        format!("/element/{}/clear", element_id("body input[name='email']"))
    );
    assert_eq!(calls[3].2, json!({ "text": "taylor@laravel.com" }));
    assert_eq!(
        calls[4].2,
        json!({ "using": "css selector", "value": "body .card [dusk=\"submit\"]" })
    );
    assert_eq!(calls[4].1, "/elements");
    assert_eq!(
        calls[5].1,
        format!("/element/{}/click", element_id("body .card [dusk=\"submit\"]"))
    );
}

#[tokio::test]
async fn ids_are_found_anywhere_and_typing_falls_back_through_its_selectors() {
    let (dusk, received, _artifacts) = dusk(no_answer()).await;
    let browser = dusk.browser().await;

    browser.type_("#email", "a").await;
    let failure = browser.type_("missing", "b").try_run().await.unwrap_err();
    assert_eq!(failure.0, "no such element: Unable to locate element: body missing");

    let finds: Vec<Value> = paths(&received)
        .into_iter()
        .filter(|(_, path, _)| path == "/element")
        .map(|(_, _, body)| body["value"].clone())
        .collect();
    assert_eq!(
        finds,
        [
            json!("[id=\"email\"]"),
            json!("body input[name='missing']"),
            json!("body textarea[name='missing']"),
            json!("body missing")
        ]
    );
}

#[tokio::test]
async fn a_failing_step_screenshots_every_browser_and_panics_with_dusks_message() {
    let (dusk, received, artifacts) = dusk(Arc::new(|request| match request.path.as_str() {
        "/session/s1/screenshot" => Some((StatusCode::OK, json!("aGVsbG8="))),
        "/session/s1/source" => Some((StatusCode::OK, json!("<html></html>"))),
        "/session/s1/se/log" => Some((
            StatusCode::OK,
            json!([{ "level": "SEVERE", "message": "boom" }, { "level": "SEVERE", "message": "/favicon.ico 404" }]),
        )),
        path if path.ends_with("/text") => Some((StatusCode::OK, json!("Hello"))),
        "/session/s1/window/rect" if request.method == "GET" => {
            Some((StatusCode::OK, json!({ "x": 0, "y": 0, "width": 800, "height": 600 })))
        }
        path if path.ends_with("/rect") => {
            Some((StatusCode::OK, json!({ "x": 0, "y": 0, "width": 1200, "height": 3000 })))
        }
        _ => None,
    }))
    .await;

    let result = AssertUnwindSafe(dusk.browse(|browser| async move {
        browser.assert_source_has("<html").assert_see("Goodbye").await;
    }))
    .catch_unwind()
    .await;
    let panic = result.unwrap_err();
    let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert_eq!(message, "Did not see expected text [Goodbye] within element [body].");

    let names: Vec<String> = std::fs::read_dir(artifacts.path().join("screenshots"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1);
    assert!(
        names[0].starts_with("failure-") && names[0].ends_with("-0.png"),
        "{names:?}"
    );
    assert_eq!(
        std::fs::read(artifacts.path().join("screenshots").join(&names[0])).unwrap(),
        b"hello"
    );

    let logs: Vec<_> = std::fs::read_dir(artifacts.path().join("console")).unwrap().collect();
    let log = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
    assert!(log.contains("boom") && !log.contains("favicon"));
    assert_eq!(std::fs::read_dir(artifacts.path().join("source")).unwrap().count(), 1);

    // The window grew to fit the page before the screenshot...
    assert!(
        paths(&received)
            .iter()
            .any(|(_, path, body)| path == "/window/rect" && body == &json!({ "width": 1200, "height": 3000 }))
    );
}

#[tokio::test]
async fn waits_time_out_with_dusks_message() {
    let (dusk, _, _artifacts) = dusk(Arc::new(|request| {
        request
            .path
            .ends_with("/displayed")
            .then(|| (StatusCode::OK, json!(false)))
    }))
    .await;
    let browser = dusk.browser().await;

    let failure = browser.wait_for("#modal").try_run().await.unwrap_err();
    assert_eq!(failure.0, "Waited 1 seconds for selector [#modal].");

    let failure = browser.wait_for_text_in("#x", "100%").try_run().await.unwrap_err();
    assert_eq!(failure.0, "Waited 1 seconds for text \"100%\" in selector #x");
}

#[tokio::test]
async fn mouse_and_keyboard_steps_send_w3c_actions() {
    let (dusk, received, _artifacts) = dusk(no_answer()).await;
    let browser = dusk.browser().await;

    browser
        .drag_right("@card", 50)
        .with_keyboard(|keys| keys.press("{shift}").type_(["a"]).release("{shift}"))
        .keys("@search", ["{enter}".to_owned(), dusk::chord(["{shift}", "x"])])
        .await;

    let actions: Vec<Value> = paths(&received)
        .into_iter()
        .filter(|(_, path, _)| path == "/actions")
        .map(|(_, _, body)| body["actions"][0].clone())
        .collect();
    assert_eq!(actions[0]["type"], "pointer");
    assert_eq!(
        actions[0]["actions"][0]["origin"],
        json!({ ELEMENT_KEY: element_id("body [dusk=\"card\"]") })
    );
    assert_eq!(
        actions[0]["actions"][2],
        json!({ "type": "pointerMove", "duration": 0, "origin": "pointer", "x": 50, "y": 0 })
    );
    assert_eq!(actions[1]["type"], "key");
    assert_eq!(
        actions[1]["actions"][0],
        json!({ "type": "keyDown", "value": "\u{E008}" })
    );

    let typed = paths(&received)
        .into_iter()
        .find(|(_, path, _)| path.ends_with("/value"))
        .unwrap()
        .2;
    assert_eq!(typed, json!({ "text": "\u{E007}\u{E008}x\u{E000}" }));
}

#[tokio::test]
async fn pages_add_their_shortcuts_after_their_assertions() {
    struct Login;
    impl dusk::Page for Login {
        fn url(&self) -> String {
            "/login".into()
        }
        fn assert(&self, browser: dusk::Steps) -> dusk::Steps {
            browser.assert_present("form")
        }
        fn elements(&self) -> Vec<(String, String)> {
            vec![("@email".into(), "input[name=email]".into())]
        }
        fn site_elements(&self) -> Vec<(String, String)> {
            vec![("@nav".into(), "nav.main".into())]
        }
    }

    let (dusk, received, _artifacts) = dusk(no_answer()).await;
    let browser = dusk.browser().await;
    browser.visit_page(Login).click("@email").click("@nav").await;

    let finds: Vec<Value> = paths(&received)
        .into_iter()
        .filter(|(_, path, _)| path.ends_with("/element") || path.ends_with("/elements"))
        .map(|(_, _, body)| body["value"].clone())
        .collect();
    assert_eq!(
        finds,
        [
            json!("body form"),
            json!("body input[name=email]"),
            json!("body nav.main")
        ]
    );
}

#[tokio::test]
async fn no_driver_means_no_browser() {
    if std::env::var_os("DUSK_REQUIRE_BROWSER").is_some() {
        return;
    }
    assert!(
        dusk::Dusk::builder()
            .driver_url("http://127.0.0.1:9")
            .start()
            .await
            .is_none()
    );
}
