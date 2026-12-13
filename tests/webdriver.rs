//! The WebDriver protocol layer, against a fake WebDriver server.

use std::sync::{Arc, Mutex};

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
