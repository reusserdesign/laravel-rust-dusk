//! A small, async client for the [W3C WebDriver protocol](https://www.w3.org/TR/webdriver2/), as
//! ChromeDriver speaks it.
//!
//! [`WebDriver`] creates sessions, and [`Session`] sends a session's commands. Each command is one
//! HTTP request, so the client works with any WebDriver server, such as ChromeDriver or a Selenium
//! grid. Commands are async: in a test, the application under test is served on the same runtime,
//! so a blocking client would stop it from answering the browser.

use std::fmt;
use std::time::Duration;

use serde_json::{Map, Value, json};

/// The key that marks an element reference in WebDriver's JSON.
pub const ELEMENT_KEY: &str = "element-6066-11e4-a52e-4f735466cecf";

/// The attributes Selenium's `getAttribute` reads as booleans, `"true"` or `None`.
const BOOLEAN_ATTRIBUTES: [&str; 22] = [
    "async",
    "autofocus",
    "autoplay",
    "checked",
    "compact",
    "complete",
    "controls",
    "declare",
    "defaultchecked",
    "defaultselected",
    "defer",
    "disabled",
    "ended",
    "hidden",
    "indeterminate",
    "loop",
    "multiple",
    "muted",
    "readonly",
    "required",
    "selected",
    "open",
];

/// A failed WebDriver command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebDriverError {
    /// The W3C error code, such as `no such element`, or `transport` when the server couldn't be
    /// reached, or `invalid response` when its answer wasn't WebDriver's JSON.
    pub error: String,
    /// The server's message.
    pub message: String,
}

impl WebDriverError {
    pub(crate) fn new(error: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            message: message.into(),
        }
    }

    /// Whether no element matched the selector.
    #[must_use]
    pub fn is_no_such_element(&self) -> bool {
        self.error == "no such element"
    }

    /// Whether another element would receive the click.
    #[must_use]
    pub fn is_click_intercepted(&self) -> bool {
        self.error == "element click intercepted"
    }

    /// Whether a script ran past the script timeout.
    #[must_use]
    pub fn is_script_timeout(&self) -> bool {
        self.error == "script timeout"
    }
}

impl fmt::Display for WebDriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = self.message.lines().next().unwrap_or_default();
        if message.is_empty() {
            f.write_str(&self.error)
        } else {
            write!(f, "{}: {message}", self.error)
        }
    }
}

impl std::error::Error for WebDriverError {}

/// The result of a WebDriver command.
pub type Result<T, E = WebDriverError> = std::result::Result<T, E>;

/// How to find an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locator {
    /// A CSS selector.
    Css,
    /// An XPath expression.
    XPath,
    /// A link's exact text.
    LinkText,
    /// A tag name.
    TagName,
}

impl Locator {
    const fn using(self) -> &'static str {
        match self {
            Self::Css => "css selector",
            Self::XPath => "xpath",
            Self::LinkText => "link text",
            Self::TagName => "tag name",
        }
    }
}

/// An element on the page, by the reference the WebDriver server gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// The server's reference.
    pub id: String,
    session: Session,
}

/// A WebDriver server, such as ChromeDriver on `http://localhost:9515`.
#[derive(Debug, Clone)]
pub struct WebDriver {
    http: reqwest::Client,
    url: String,
}

impl WebDriver {
    /// A client for the server at `url`.
    #[must_use]
    pub fn new(url: impl Into<String>) -> Self {
        crate::install_crypto_provider();
        Self {
            // ChromeDriver closes connections that a pooled client would try to reuse, so each
            // command opens its own, and a browser that stops answering can't hang a test...
            http: reqwest::Client::builder()
                .no_proxy()
                .pool_max_idle_per_host(0)
                .timeout(Duration::from_secs(120))
                .build()
                .expect("the WebDriver HTTP client builds"),
            url: url.into().trim_end_matches('/').to_owned(),
        }
    }

    /// The server's URL.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Whether the server is ready to create sessions.
    pub async fn ready(&self) -> bool {
        let Ok(value) = send(&self.http, reqwest::Method::GET, &format!("{}/status", self.url), None).await else {
            return false;
        };
        value.get("ready").and_then(Value::as_bool).unwrap_or(true)
    }

    /// Start a browser with `capabilities`, which go in `alwaysMatch`.
    ///
    /// # Errors
    ///
    /// Fails when the server can't start the browser, such as when Chrome isn't installed.
    pub async fn new_session(&self, capabilities: Value) -> Result<Session> {
        let value = send(
            &self.http,
            reqwest::Method::POST,
            &format!("{}/session", self.url),
            Some(json!({ "capabilities": { "alwaysMatch": capabilities } })),
        )
        .await?;
        let id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| WebDriverError::new("invalid response", format!("no session ID in {value}")))?;
        let capabilities = value.get("capabilities").cloned().unwrap_or(Value::Null);

        Ok(Session {
            http: self.http.clone(),
            url: format!("{}/session/{id}", self.url),
            id: id.to_owned(),
            browser_name: capabilities
                .get("browserName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    }
}

/// A browser session.
#[derive(Debug, Clone)]
pub struct Session {
    http: reqwest::Client,
    url: String,
    id: String,
    browser_name: String,
}

impl PartialEq for Session {
    fn eq(&self, other: &Self) -> bool {
        self.url == other.url
    }
}

impl Eq for Session {}

async fn send(http: &reqwest::Client, method: reqwest::Method, url: &str, body: Option<Value>) -> Result<Value> {
    let mut request = http.request(method.clone(), url);
    if let Some(body) = body {
        request = request
            .header("content-type", "application/json; charset=utf-8")
            .body(body.to_string());
    } else if method == reqwest::Method::POST {
        request = request
            .header("content-type", "application/json; charset=utf-8")
            .body("{}");
    }
    let response = request
        .send()
        .await
        .map_err(|error| WebDriverError::new("transport", error.to_string()))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| WebDriverError::new("transport", error.to_string()))?;
    let parsed: Value = serde_json::from_str(&text).map_err(|_| {
        WebDriverError::new(
            "invalid response",
            format!("{status} from {url}: {}", text.chars().take(200).collect::<String>()),
        )
    })?;
    let value = parsed.get("value").cloned().unwrap_or(Value::Null);
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        let message = value.get("message").and_then(Value::as_str).unwrap_or_default();
        return Err(WebDriverError::new(error, message));
    }
    if !status.is_success() {
        return Err(WebDriverError::new(
            "unknown error",
            format!("{status} from {url}: {text}"),
        ));
    }
    // The legacy protocol's session response puts the ID beside the value...
    if let (Some(id), Value::Object(mut capabilities)) = (parsed.get("sessionId"), value.clone())
        && !capabilities.contains_key("sessionId")
    {
        let mut answer = Map::new();
        answer.insert("sessionId".into(), id.clone());
        answer.insert("capabilities".into(), Value::Object(std::mem::take(&mut capabilities)));
        return Ok(Value::Object(answer));
    }

    Ok(value)
}

fn element_id(value: &Value) -> Option<String> {
    value
        .get(ELEMENT_KEY)
        .or_else(|| value.get("ELEMENT"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

impl Session {
    /// The session's ID.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The browser's name, such as `chrome`.
    #[must_use]
    pub fn browser_name(&self) -> &str {
        &self.browser_name
    }

    async fn get(&self, path: &str) -> Result<Value> {
        send(&self.http, reqwest::Method::GET, &format!("{}{path}", self.url), None).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        send(
            &self.http,
            reqwest::Method::POST,
            &format!("{}{path}", self.url),
            Some(body),
        )
        .await
    }

    async fn delete(&self, path: &str) -> Result<Value> {
        send(
            &self.http,
            reqwest::Method::DELETE,
            &format!("{}{path}", self.url),
            None,
        )
        .await
    }

    fn element(&self, value: &Value) -> Result<Element> {
        element_id(value)
            .map(|id| Element {
                id,
                session: self.clone(),
            })
            .ok_or_else(|| WebDriverError::new("invalid response", format!("not an element: {value}")))
    }

    /// End the session, which closes the browser.
    ///
    /// # Errors
    ///
    /// Fails when the server can't end it.
    pub async fn quit(&self) -> Result<()> {
        send(&self.http, reqwest::Method::DELETE, &self.url, None)
            .await
            .map(drop)
    }

    /// Navigate to `url`.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't navigate.
    pub async fn navigate(&self, url: &str) -> Result<()> {
        self.post("/url", json!({ "url": url })).await.map(drop)
    }

    /// The URL of the current page.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't say.
    pub async fn current_url(&self) -> Result<String> {
        Ok(self.get("/url").await?.as_str().unwrap_or_default().to_owned())
    }

    /// Go back in history.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn back(&self) -> Result<()> {
        self.post("/back", json!({})).await.map(drop)
    }

    /// Go forward in history.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn forward(&self) -> Result<()> {
        self.post("/forward", json!({})).await.map(drop)
    }

    /// Reload the page.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn refresh(&self) -> Result<()> {
        self.post("/refresh", json!({})).await.map(drop)
    }

    /// The page's title.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't say.
    pub async fn title(&self) -> Result<String> {
        Ok(self.get("/title").await?.as_str().unwrap_or_default().to_owned())
    }

    /// The page's source.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't say.
    pub async fn source(&self) -> Result<String> {
        Ok(self.get("/source").await?.as_str().unwrap_or_default().to_owned())
    }

    /// Run `script` as the body of a function called with `args`, and return what it returns.
    ///
    /// # Errors
    ///
    /// Fails when the script throws.
    pub async fn execute(&self, script: &str, args: Vec<Value>) -> Result<Value> {
        self.post("/execute/sync", json!({ "script": script, "args": args }))
            .await
    }

    /// Run `script`, which calls its last argument when it's done, and return what it passes.
    ///
    /// # Errors
    ///
    /// Fails when the script throws or runs past the script timeout.
    pub async fn execute_async(&self, script: &str, args: Vec<Value>) -> Result<Value> {
        self.post("/execute/async", json!({ "script": script, "args": args }))
            .await
    }

    /// Set the script timeout.
    ///
    /// # Errors
    ///
    /// Fails when the browser rejects it.
    pub async fn set_script_timeout(&self, timeout: Duration) -> Result<()> {
        let script = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        self.post("/timeouts", json!({ "script": script })).await.map(drop)
    }

    /// The first element that matches.
    ///
    /// # Errors
    ///
    /// Fails with `no such element` when none does.
    pub async fn find(&self, locator: Locator, value: &str) -> Result<Element> {
        let found = self
            .post("/element", json!({ "using": locator.using(), "value": value }))
            .await?;
        self.element(&found)
    }

    /// Every element that matches.
    ///
    /// # Errors
    ///
    /// Fails when the selector is invalid.
    pub async fn find_all(&self, locator: Locator, value: &str) -> Result<Vec<Element>> {
        let found = self
            .post("/elements", json!({ "using": locator.using(), "value": value }))
            .await?;
        found
            .as_array()
            .map(|all| all.iter().map(|value| self.element(value)).collect())
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    /// The focused element.
    ///
    /// # Errors
    ///
    /// Fails when there's none.
    pub async fn active_element(&self) -> Result<Element> {
        let found = self.get("/element/active").await?;
        self.element(&found)
    }

    /// The window's position and size, as `(x, y, width, height)`.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't say.
    pub async fn window_rect(&self) -> Result<(i64, i64, i64, i64)> {
        let rect = self.get("/window/rect").await?;
        let number = |key: &str| rect.get(key).and_then(Value::as_f64).unwrap_or_default() as i64;
        Ok((number("x"), number("y"), number("width"), number("height")))
    }

    /// Change the window's position or size.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn set_window_rect(
        &self,
        x: Option<i64>,
        y: Option<i64>,
        width: Option<i64>,
        height: Option<i64>,
    ) -> Result<()> {
        let mut rect = Map::new();
        for (key, value) in [("x", x), ("y", y), ("width", width), ("height", height)] {
            if let Some(value) = value {
                rect.insert(key.into(), value.into());
            }
        }
        self.post("/window/rect", Value::Object(rect)).await.map(drop)
    }

    /// Maximize the window.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn maximize(&self) -> Result<()> {
        self.post("/window/maximize", json!({})).await.map(drop)
    }

    /// A PNG screenshot of the viewport.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't take one.
    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        decode_png(&self.get("/screenshot").await?)
    }

    /// Every cookie.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't say.
    pub async fn cookies(&self) -> Result<Vec<Value>> {
        Ok(self.get("/cookie").await?.as_array().cloned().unwrap_or_default())
    }

    /// The cookie named `name`, or `None`.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't say.
    pub async fn cookie(&self, name: &str) -> Result<Option<Value>> {
        match self.get(&format!("/cookie/{}", encode_segment(name))).await {
            Ok(cookie) => Ok(Some(cookie)),
            Err(error) if error.error == "no such cookie" => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Add a cookie, an object with at least `name` and `value`.
    ///
    /// # Errors
    ///
    /// Fails when the browser rejects it.
    pub async fn add_cookie(&self, cookie: Value) -> Result<()> {
        self.post("/cookie", json!({ "cookie": cookie })).await.map(drop)
    }

    /// Delete the cookie named `name`.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn delete_cookie(&self, name: &str) -> Result<()> {
        self.delete(&format!("/cookie/{}", encode_segment(name)))
            .await
            .map(drop)
    }

    /// Delete every cookie.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn delete_cookies(&self) -> Result<()> {
        self.delete("/cookie").await.map(drop)
    }

    /// Accept the open dialog.
    ///
    /// # Errors
    ///
    /// Fails with `no such alert` when there's none.
    pub async fn accept_alert(&self) -> Result<()> {
        self.post("/alert/accept", json!({})).await.map(drop)
    }

    /// Dismiss the open dialog.
    ///
    /// # Errors
    ///
    /// Fails with `no such alert` when there's none.
    pub async fn dismiss_alert(&self) -> Result<()> {
        self.post("/alert/dismiss", json!({})).await.map(drop)
    }

    /// The open dialog's message.
    ///
    /// # Errors
    ///
    /// Fails with `no such alert` when there's none.
    pub async fn alert_text(&self) -> Result<String> {
        Ok(self.get("/alert/text").await?.as_str().unwrap_or_default().to_owned())
    }

    /// Type into the open prompt.
    ///
    /// # Errors
    ///
    /// Fails with `no such alert` when there's none.
    pub async fn send_alert_text(&self, text: &str) -> Result<()> {
        self.post("/alert/text", json!({ "text": text })).await.map(drop)
    }

    /// Switch to the frame `element`, or to the top-level page with `None`.
    ///
    /// # Errors
    ///
    /// Fails when the element isn't a frame.
    pub async fn switch_to_frame(&self, element: Option<&Element>) -> Result<()> {
        let id = element.map_or(Value::Null, Element::reference);
        self.post("/frame", json!({ "id": id })).await.map(drop)
    }

    /// Perform input actions, as `{"actions": [...]}` holds them.
    ///
    /// # Errors
    ///
    /// Fails when the browser rejects them.
    pub async fn perform_actions(&self, actions: Value) -> Result<()> {
        self.post("/actions", json!({ "actions": actions })).await.map(drop)
    }

    /// Release every key and button that actions hold down.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't.
    pub async fn release_actions(&self) -> Result<()> {
        self.delete("/actions").await.map(drop)
    }

    /// The browser's log of `kind`, such as `browser` for the console. ChromeDriver keeps it when
    /// the session asked for it with `goog:loggingPrefs`.
    ///
    /// # Errors
    ///
    /// Fails when the browser doesn't keep logs.
    pub async fn log(&self, kind: &str) -> Result<Vec<Value>> {
        Ok(self
            .post("/se/log", json!({ "type": kind }))
            .await?
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
}

fn decode_png(value: &Value) -> Result<Vec<u8>> {
    let encoded = value
        .as_str()
        .ok_or_else(|| WebDriverError::new("invalid response", "the screenshot isn't base64"))?;
    crate::base64::decode(encoded).ok_or_else(|| WebDriverError::new("invalid response", "the screenshot isn't base64"))
}

/// A URL path segment, with the characters a cookie name may hold escaped.
fn encode_segment(segment: &str) -> String {
    let mut encoded = String::new();
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

impl Element {
    /// The element as an argument to a script or command.
    #[must_use]
    pub fn reference(&self) -> Value {
        json!({ ELEMENT_KEY: self.id })
    }

    fn path(&self, rest: &str) -> String {
        format!("/element/{}{rest}", self.id)
    }

    /// Click the element.
    ///
    /// # Errors
    ///
    /// Fails when it can't be clicked, such as when another element covers it.
    pub async fn click(&self) -> Result<()> {
        self.session.post(&self.path("/click"), json!({})).await.map(drop)
    }

    /// Clear a field.
    ///
    /// # Errors
    ///
    /// Fails when the element isn't editable.
    pub async fn clear(&self) -> Result<()> {
        self.session.post(&self.path("/clear"), json!({})).await.map(drop)
    }

    /// Type `text`, which may hold WebDriver's key codes.
    ///
    /// # Errors
    ///
    /// Fails when the element can't take keys.
    pub async fn send_keys(&self, text: &str) -> Result<()> {
        self.session
            .post(&self.path("/value"), json!({ "text": text }))
            .await
            .map(drop)
    }

    /// The element's visible text.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn text(&self) -> Result<String> {
        Ok(self
            .session
            .get(&self.path("/text"))
            .await?
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    /// The element's attribute, with Selenium's `getAttribute` meaning, as php-webdriver reads
    /// it: `value` is the current value, and a boolean attribute, such as `checked`, is `"true"`
    /// or `None`. `None` when the element has no such attribute.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn attribute(&self, name: &str) -> Result<Option<String>> {
        let lower = name.to_ascii_lowercase();
        if lower == "value" {
            return Ok(match self.property("value").await? {
                Value::Null => self.raw_attribute(name).await?,
                Value::String(value) => Some(value),
                other => Some(other.to_string()),
            });
        }
        if BOOLEAN_ATTRIBUTES.contains(&lower.as_str()) {
            let property = self.property(&lower).await?;
            let set = property.as_bool().unwrap_or(false) || self.raw_attribute(name).await?.is_some();
            return Ok(set.then(|| "true".to_owned()));
        }
        self.raw_attribute(name).await
    }

    /// The element's attribute exactly as the markup has it, or `None`.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn raw_attribute(&self, name: &str) -> Result<Option<String>> {
        let value = self.session.get(&self.path(&format!("/attribute/{name}"))).await?;
        Ok(match value {
            Value::Null => None,
            Value::String(value) => Some(value),
            other => Some(other.to_string()),
        })
    }

    /// The element's property.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn property(&self, name: &str) -> Result<Value> {
        self.session.get(&self.path(&format!("/property/{name}"))).await
    }

    /// The element's tag name, in lowercase.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn tag_name(&self) -> Result<String> {
        Ok(self
            .session
            .get(&self.path("/name"))
            .await?
            .as_str()
            .unwrap_or_default()
            .to_lowercase())
    }

    /// Whether a checkbox, radio button, or option is selected.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn is_selected(&self) -> Result<bool> {
        Ok(self
            .session
            .get(&self.path("/selected"))
            .await?
            .as_bool()
            .unwrap_or(false))
    }

    /// Whether the element is enabled.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn is_enabled(&self) -> Result<bool> {
        Ok(self
            .session
            .get(&self.path("/enabled"))
            .await?
            .as_bool()
            .unwrap_or(false))
    }

    /// Whether the element is displayed.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn is_displayed(&self) -> Result<bool> {
        Ok(self
            .session
            .get(&self.path("/displayed"))
            .await?
            .as_bool()
            .unwrap_or(false))
    }

    /// The element's position and size, as `(x, y, width, height)`.
    ///
    /// # Errors
    ///
    /// Fails when the element went stale.
    pub async fn rect(&self) -> Result<(f64, f64, f64, f64)> {
        let rect = self.session.get(&self.path("/rect")).await?;
        let number = |key: &str| rect.get(key).and_then(Value::as_f64).unwrap_or_default();
        Ok((number("x"), number("y"), number("width"), number("height")))
    }

    /// A PNG screenshot of the element.
    ///
    /// # Errors
    ///
    /// Fails when the browser can't take one.
    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        decode_png(&self.session.get(&self.path("/screenshot")).await?)
    }

    /// The first element inside this one that matches.
    ///
    /// # Errors
    ///
    /// Fails with `no such element` when none does.
    pub async fn find(&self, locator: Locator, value: &str) -> Result<Element> {
        let found = self
            .session
            .post(
                &self.path("/element"),
                json!({ "using": locator.using(), "value": value }),
            )
            .await?;
        self.session.element(&found)
    }

    /// Every element inside this one that matches.
    ///
    /// # Errors
    ///
    /// Fails when the selector is invalid.
    pub async fn find_all(&self, locator: Locator, value: &str) -> Result<Vec<Element>> {
        let found = self
            .session
            .post(
                &self.path("/elements"),
                json!({ "using": locator.using(), "value": value }),
            )
            .await?;
        found
            .as_array()
            .map(|all| all.iter().map(|value| self.session.element(value)).collect())
            .unwrap_or_else(|| Ok(Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_show_their_code_and_first_line() {
        let error = WebDriverError::new("no such element", "Unable to locate element\n  (Session info: chrome)");
        assert_eq!(error.to_string(), "no such element: Unable to locate element");
        assert!(error.is_no_such_element());
    }

    #[test]
    fn segments_are_escaped() {
        assert_eq!(encode_segment("laravel_session"), "laravel_session");
        assert_eq!(encode_segment("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn element_references_use_the_w3c_key() {
        assert_eq!(element_id(&json!({ ELEMENT_KEY: "abc" })).as_deref(), Some("abc"));
        assert_eq!(element_id(&json!({ "ELEMENT": "legacy" })).as_deref(), Some("legacy"));
        assert_eq!(element_id(&json!({})), None);
    }
}
