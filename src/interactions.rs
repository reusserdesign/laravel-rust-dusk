//! Interacting with elements, the mouse, the keyboard, cookies, JavaScript, and authentication,
//! after Dusk's `InteractsWith*` concerns.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{KeyInit, Mac};
use serde_json::{Map, Value, json};

use crate::browser::{Browser, Failure, StepResult, Steps, ensure, forward};
use crate::keys;
use crate::os;
use crate::webdriver::{Element, Locator};

/// JavaScript that finds the elements matching `arguments[0]` whose text contains `arguments[1]`,
/// as Dusk's jQuery `:contains(...)` does, then runs `then`, which may use `visible`.
fn find_link_script(then: &str) -> String {
    format!(
        "var selector = arguments[0], text = arguments[1];\
         var visible = function (el) {{ return !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length); }};\
         var matching = Array.prototype.slice.call(document.querySelectorAll(selector))\
             .filter(function (el) {{ return (el.textContent || '').indexOf(text) !== -1; }});\
         {then}"
    )
}

/// The pointer input source for WebDriver actions.
fn pointer(actions: Vec<Value>) -> Value {
    json!([{ "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" }, "actions": actions }])
}

fn move_to(element: Option<&Element>) -> Value {
    match element {
        Some(element) => json!({ "type": "pointerMove", "duration": 0, "origin": element.reference(), "x": 0, "y": 0 }),
        None => json!({ "type": "pointerMove", "duration": 0, "origin": "pointer", "x": 0, "y": 0 }),
    }
}

fn move_by(x: i64, y: i64) -> Value {
    json!({ "type": "pointerMove", "duration": 0, "origin": "pointer", "x": x, "y": y })
}

fn down(button: u8) -> Value {
    json!({ "type": "pointerDown", "button": button })
}

fn up(button: u8) -> Value {
    json!({ "type": "pointerUp", "button": button })
}

fn key_actions(actions: Vec<Value>) -> Value {
    json!([{ "type": "key", "id": "keyboard", "actions": actions }])
}

/// Keys to press, release, and type, for [`with_keyboard`](Steps::with_keyboard), after
/// `Laravel\Dusk\Keyboard`. Keys may be named in braces, such as `{shift}`.
#[derive(Debug, Default, Clone)]
pub struct Keyboard {
    actions: Vec<Value>,
}

impl Keyboard {
    /// Press `key` and hold it.
    #[must_use]
    pub fn press(mut self, key: &str) -> Self {
        for code in keys::parse(key).chars() {
            self.actions
                .push(json!({ "type": "keyDown", "value": code.to_string() }));
        }
        self
    }

    /// Release `key`.
    #[must_use]
    pub fn release(mut self, key: &str) -> Self {
        for code in keys::parse(key).chars() {
            self.actions.push(json!({ "type": "keyUp", "value": code.to_string() }));
        }
        self
    }

    /// Type `keys`, one after another.
    #[must_use]
    pub fn type_<I: IntoIterator<Item = S>, S: AsRef<str>>(mut self, keys: I) -> Self {
        for code in keys::encode(keys).chars() {
            self.actions
                .push(json!({ "type": "keyDown", "value": code.to_string() }));
            self.actions.push(json!({ "type": "keyUp", "value": code.to_string() }));
        }
        self
    }

    /// Wait `milliseconds`.
    #[must_use]
    pub fn pause(mut self, milliseconds: u64) -> Self {
        self.actions.push(json!({ "type": "pause", "duration": milliseconds }));
        self
    }
}

/// The modifier `control_click` holds: Command on a Mac, Control elsewhere.
const fn control_key() -> char {
    if os::on_mac() { '\u{E03D}' } else { '\u{E009}' }
}

/// A random index below `len`, for `select_random`.
fn random_index(len: usize) -> usize {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    (hasher.finish() % len as u64) as usize
}

async fn select_options(b: &Browser, field: &str, values: Option<Vec<String>>) -> StepResult {
    let element = b.resolver().resolve_for_selection(b.session(), field).await?;
    let options = element.find_all(Locator::Css, "option:not([disabled])").await?;
    let mut multiple = false;
    if element.tag_name().await? == "select" {
        multiple = element.attribute("multiple").await?.is_some_and(|m| m != "false");
        if multiple {
            for option in element.find_all(Locator::TagName, "option").await? {
                if option.is_selected().await? {
                    option.click().await?;
                }
            }
        }
    }
    match values {
        None => {
            if !options.is_empty() {
                options[random_index(options.len())].click().await?;
            }
        }
        Some(values) => {
            for option in options {
                let value = option.attribute("value").await?.unwrap_or_default();
                if values.contains(&value) {
                    option.click().await?;
                    if !multiple {
                        break;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) async fn click_selector(b: &Browser, selector: Option<&str>) -> StepResult {
    let Some(selector) = selector else {
        b.session().perform_actions(pointer(vec![down(0), up(0)])).await?;
        return Ok(());
    };
    let mut intercepted = None;
    for element in b.resolver().all(b.session(), selector).await {
        match element.click().await {
            Ok(()) => return Ok(()),
            Err(error) if error.is_click_intercepted() => intercepted = Some(error),
            Err(error) => return Err(error.into()),
        }
    }
    Err(intercepted.map_or_else(
        || Failure(format!("Unable to locate element with selector [{selector}].")),
        Failure::from,
    ))
}

async fn pointer_action(b: &Browser, selector: Option<String>, actions: Vec<Value>) -> StepResult {
    let mut all = Vec::new();
    if let Some(selector) = selector {
        let element = b.resolver().find_or_fail(b.session(), &selector).await?;
        all.push(move_to(Some(&element)));
    }
    all.extend(actions);
    Ok(b.session().perform_actions(pointer(all)).await?)
}

/// The prefix Laravel puts before an encrypted cookie's value: an HMAC of the cookie's name.
pub(crate) fn cookie_value_prefix(name: &str, key: &[u8]) -> String {
    let mut mac = <hmac::Hmac<sha1::Sha1> as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any size");
    mac.update(name.as_bytes());
    mac.update(b"v2");
    format!("{}|", hex::encode(mac.finalize().into_bytes()))
}

/// `%XX` escapes decoded, as PHP's `rawurldecode`.
pub(crate) fn raw_url_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = bytes.get(i + 1..i + 3)
            && let Some(byte) = std::str::from_utf8(hex)
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Steps {
    /// Click the visible link whose text contains `link`.
    pub fn click_link(self, link: impl Into<String>) -> Self {
        self.click_link_in(link, "a")
    }

    /// Click the visible `element` whose text contains `link`, such as a `button`.
    pub fn click_link_in(self, link: impl Into<String>, element: impl Into<String>) -> Self {
        let (link, element) = (link.into(), element.into());
        self.step(move |b| async move {
            let script = find_link_script(
                "var found = matching.filter(visible)[0]; if (!found) { return false; } found.click(); return true;",
            );
            let clicked = b
                .session()
                .execute(&script, vec![json!(b.format(&element)), json!(link)])
                .await?;
            ensure(clicked == json!(true), || format!("Unable to locate link [{link}]."))
        })
    }

    /// Set the element's value directly, without typing.
    pub fn set_value(self, selector: impl Into<String>, value: impl Into<String>) -> Self {
        let (selector, value) = (selector.into(), value.into());
        self.step(move |b| async move {
            b.session()
                .execute(
                    "document.querySelector(arguments[0]).value = arguments[1];",
                    vec![json!(b.format(&selector)), json!(value)],
                )
                .await?;
            Ok(())
        })
    }

    /// Send keys to the element. A key in braces, such as `{enter}`, is that key, and
    /// [`chord`](crate::chord) holds keys together.
    pub fn keys<I: IntoIterator<Item = S>, S: AsRef<str>>(self, selector: impl Into<String>, keys: I) -> Self {
        let selector = selector.into();
        let encoded = keys::encode(keys);
        self.step(move |b| async move {
            let element = b.resolver().find_or_fail(b.session(), &selector).await?;
            Ok(element.send_keys(&encoded).await?)
        })
    }

    /// Clear the field, then type `value` into it. Dusk calls it `type`, a Rust keyword.
    pub fn type_(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            let element = b.resolver().resolve_for_typing(b.session(), &field).await?;
            element.clear().await?;
            Ok(element.send_keys(&value).await?)
        })
    }

    /// Clear the field, then type `value` a character at a time, 100 milliseconds apart.
    pub fn type_slowly(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.type_slowly_with_pause(field, value, 100)
    }

    /// Clear the field, then type `value` a character at a time, `pause` milliseconds apart.
    pub fn type_slowly_with_pause(self, field: impl Into<String>, value: impl Into<String>, pause: u64) -> Self {
        let field = field.into();
        self.clear(field.clone()).append_slowly_with_pause(field, value, pause)
    }

    /// Type `value` after what the field holds.
    pub fn append(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            let element = b.resolver().resolve_for_typing(b.session(), &field).await?;
            Ok(element.send_keys(&value).await?)
        })
    }

    /// Type `value` after what the field holds, a character at a time, 100 milliseconds apart.
    pub fn append_slowly(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.append_slowly_with_pause(field, value, 100)
    }

    /// Type `value` after what the field holds, a character at a time, `pause` milliseconds apart.
    pub fn append_slowly_with_pause(self, field: impl Into<String>, value: impl Into<String>, pause: u64) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            for character in value.chars() {
                let element = b.resolver().resolve_for_typing(b.session(), &field).await?;
                element.send_keys(&character.to_string()).await?;
                tokio::time::sleep(Duration::from_millis(pause)).await;
            }
            Ok(())
        })
    }

    /// Clear the field.
    pub fn clear(self, field: impl Into<String>) -> Self {
        let field = field.into();
        self.step(move |b| async move {
            Ok(b.resolver()
                .resolve_for_typing(b.session(), &field)
                .await?
                .clear()
                .await?)
        })
    }

    /// Choose the option with `value` in the `select` `field`.
    pub fn select(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move { select_options(&b, &field, Some(vec![value])).await })
    }

    /// Choose the options with `values` in the multiple `select` `field`, after clearing it.
    pub fn select_many<I: IntoIterator<Item = S>, S: Into<String>>(self, field: impl Into<String>, values: I) -> Self {
        let field = field.into();
        let values: Vec<String> = values.into_iter().map(Into::into).collect();
        self.step(move |b| async move { select_options(&b, &field, Some(values)).await })
    }

    /// Choose a random enabled option in the `select` `field`, as Dusk's `select` without a value.
    pub fn select_random(self, field: impl Into<String>) -> Self {
        let field = field.into();
        self.step(move |b| async move { select_options(&b, &field, None).await })
    }

    /// Choose the radio button with `value` in the group `field`.
    pub fn radio(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            Ok(b.resolver()
                .resolve_for_radio_selection(b.session(), &field, Some(&value))
                .await?
                .click()
                .await?)
        })
    }

    /// Check the checkbox `field`.
    pub fn check(self, field: impl Into<String>) -> Self {
        self.set_checked(Some(field.into()), None, true)
    }

    /// Check the checkbox `field` with `value`.
    pub fn check_value(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.set_checked(Some(field.into()), Some(value.into()), true)
    }

    /// Uncheck the checkbox `field`.
    pub fn uncheck(self, field: impl Into<String>) -> Self {
        self.set_checked(Some(field.into()), None, false)
    }

    /// Uncheck the checkbox `field` with `value`.
    pub fn uncheck_value(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.set_checked(Some(field.into()), Some(value.into()), false)
    }

    fn set_checked(self, field: Option<String>, value: Option<String>, checked: bool) -> Self {
        self.step(move |b| async move {
            let element = b
                .resolver()
                .resolve_for_checking(b.session(), field.as_deref(), value.as_deref())
                .await?;
            if element.is_selected().await? != checked {
                element.click().await?;
            }
            Ok(())
        })
    }

    /// Attach the file at `path` to the file input `field`.
    pub fn attach(self, field: impl Into<String>, path: impl AsRef<Path>) -> Self {
        let field = field.into();
        let path = std::path::absolute(path.as_ref()).unwrap_or_else(|_| path.as_ref().to_path_buf());
        self.step(move |b| async move {
            let element = b.resolver().resolve_for_attachment(b.session(), &field).await?;
            Ok(element.send_keys(&path.to_string_lossy()).await?)
        })
    }

    /// Press the button `button` names, by ID, selector, name, value, or text.
    pub fn press(self, button: impl Into<String>) -> Self {
        let button = button.into();
        self.step(move |b| async move {
            Ok(b.resolver()
                .resolve_for_button_press(b.session(), &button)
                .await?
                .click()
                .await?)
        })
    }

    /// Press the button, then wait up to 5 seconds for it to be enabled again.
    pub fn press_and_wait_for(self, button: impl Into<String>) -> Self {
        self.press_and_wait_for_seconds(button, 5)
    }

    /// Press the button, then wait up to `seconds` for it to be enabled again.
    pub fn press_and_wait_for_seconds(self, button: impl Into<String>, seconds: u64) -> Self {
        let button = button.into();
        self.step(move |b| async move {
            let element = b.resolver().resolve_for_button_press(b.session(), &button).await?;
            element.click().await?;
            crate::waits::wait_using(&b, seconds, 100, None, move |_| {
                let element = element.clone();
                async move { Ok(element.is_enabled().await?) }
            })
            .await
        })
    }

    /// Drag the element `from` onto the element `to`.
    pub fn drag(self, from: impl Into<String>, to: impl Into<String>) -> Self {
        let (from, to) = (from.into(), to.into());
        self.step(move |b| async move {
            let from = b.resolver().find_or_fail(b.session(), &from).await?;
            let to = b.resolver().find_or_fail(b.session(), &to).await?;
            b.session()
                .perform_actions(pointer(vec![move_to(Some(&from)), down(0), move_to(Some(&to)), up(0)]))
                .await?;
            Ok(())
        })
    }

    /// Drag the element up by `offset` pixels.
    pub fn drag_up(self, selector: impl Into<String>, offset: i64) -> Self {
        self.drag_offset(selector, 0, -offset)
    }

    /// Drag the element down by `offset` pixels.
    pub fn drag_down(self, selector: impl Into<String>, offset: i64) -> Self {
        self.drag_offset(selector, 0, offset)
    }

    /// Drag the element left by `offset` pixels.
    pub fn drag_left(self, selector: impl Into<String>, offset: i64) -> Self {
        self.drag_offset(selector, -offset, 0)
    }

    /// Drag the element right by `offset` pixels.
    pub fn drag_right(self, selector: impl Into<String>, offset: i64) -> Self {
        self.drag_offset(selector, offset, 0)
    }

    /// Drag the element by `x` and `y` pixels.
    pub fn drag_offset(self, selector: impl Into<String>, x: i64, y: i64) -> Self {
        let selector = selector.into();
        self.step(move |b| async move { pointer_action(&b, Some(selector), vec![down(0), move_by(x, y), up(0)]).await })
    }

    /// Accept the open dialog.
    pub fn accept_dialog(self) -> Self {
        self.step(|b| async move { Ok(b.session().accept_alert().await?) })
    }

    /// Type `value` into the open prompt.
    pub fn type_in_dialog(self, value: impl Into<String>) -> Self {
        let value = value.into();
        self.step(move |b| async move { Ok(b.session().send_alert_text(&value).await?) })
    }

    /// Dismiss the open dialog.
    pub fn dismiss_dialog(self) -> Self {
        self.step(|b| async move { Ok(b.session().dismiss_alert().await?) })
    }

    /// Move the mouse by `x` and `y` pixels.
    pub fn move_mouse(self, x: i64, y: i64) -> Self {
        self.step(move |b| async move { Ok(b.session().perform_actions(pointer(vec![move_by(x, y)])).await?) })
    }

    /// Move the mouse over the element.
    pub fn mouseover(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move { pointer_action(&b, Some(selector), Vec::new()).await })
    }

    /// Click the element, or with `None`, wherever the mouse is. When another element covers a
    /// match, the next match gets the click.
    pub fn click<'a>(self, selector: impl Into<Option<&'a str>>) -> Self {
        let selector = selector.into().map(str::to_owned);
        self.step(move |b| async move { click_selector(&b, selector.as_deref()).await })
    }

    /// Click the topmost element at the point.
    pub fn click_at_point(self, x: i64, y: i64) -> Self {
        self.step(move |b| async move {
            b.session()
                .execute(&format!("document.elementFromPoint({x}, {y}).click()"), Vec::new())
                .await?;
            Ok(())
        })
    }

    /// Click the element the XPath expression finds.
    pub fn click_at_xpath(self, expression: impl Into<String>) -> Self {
        let expression = expression.into();
        self.step(move |b| async move { Ok(b.session().find(Locator::XPath, &expression).await?.click().await?) })
    }

    /// Press the mouse button on the element, or with `None`, wherever the mouse is, and hold it.
    pub fn click_and_hold<'a>(self, selector: impl Into<Option<&'a str>>) -> Self {
        let selector = selector.into().map(str::to_owned);
        self.step(move |b| async move { pointer_action(&b, selector, vec![down(0)]).await })
    }

    /// Wait for the element to be enabled, then click it.
    pub fn click_when_enabled(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.wait_until_enabled(selector.clone())
            .step(move |b| async move { click_selector(&b, Some(&selector)).await })
    }

    /// Wait for the element to be visible, then click it.
    pub fn click_when_visible(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.wait_for(selector.clone())
            .step(move |b| async move { click_selector(&b, Some(&selector)).await })
    }

    /// Double-click the element, or with `None`, wherever the mouse is.
    pub fn double_click<'a>(self, selector: impl Into<Option<&'a str>>) -> Self {
        let selector = selector.into().map(str::to_owned);
        self.step(move |b| async move { pointer_action(&b, selector, vec![down(0), up(0), down(0), up(0)]).await })
    }

    /// Right-click the element, or with `None`, wherever the mouse is.
    pub fn right_click<'a>(self, selector: impl Into<Option<&'a str>>) -> Self {
        let selector = selector.into().map(str::to_owned);
        self.step(move |b| async move { pointer_action(&b, selector, vec![down(2), up(2)]).await })
    }

    /// Click the element holding Command on a Mac, or Control elsewhere.
    pub fn control_click<'a>(self, selector: impl Into<Option<&'a str>>) -> Self {
        let selector = selector.into().map(str::to_owned);
        self.step(move |b| async move {
            let key = control_key().to_string();
            b.session()
                .perform_actions(key_actions(vec![json!({ "type": "keyDown", "value": key })]))
                .await?;
            let clicked = click_selector(&b, selector.as_deref()).await;
            b.session()
                .perform_actions(key_actions(vec![json!({ "type": "keyUp", "value": key })]))
                .await?;
            clicked
        })
    }

    /// Release the mouse button.
    pub fn release_mouse(self) -> Self {
        self.step(|b| async move { Ok(b.session().perform_actions(pointer(vec![up(0)])).await?) })
    }

    /// Press, release, and type keys with a [`Keyboard`].
    pub fn with_keyboard(self, keyboard: impl FnOnce(Keyboard) -> Keyboard + Send + 'static) -> Self {
        self.step(move |b| async move {
            let actions = keyboard(Keyboard::default()).actions;
            if actions.is_empty() {
                return Ok(());
            }
            Ok(b.session().perform_actions(key_actions(actions)).await?)
        })
    }

    /// Set the cookie, encrypted as the application encrypts its cookies.
    pub fn set_cookie(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.add_cookie(name, value, None, Map::new(), true)
    }

    /// Set the cookie without encrypting it.
    pub fn set_plain_cookie(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.add_cookie(name, value, None, Map::new(), false)
    }

    /// Set the cookie, with an expiry as a Unix timestamp and WebDriver's other cookie fields, such
    /// as `path` or `httpOnly`, encrypted when `encrypt` is set.
    pub fn add_cookie(
        self,
        name: impl Into<String>,
        value: impl Into<String>,
        expiry: Option<i64>,
        options: Map<String, Value>,
        encrypt: bool,
    ) -> Self {
        let (name, value) = (name.into(), value.into());
        self.step(move |b| async move {
            let value = if encrypt {
                let encrypter = b.shared().encrypter.as_ref().ok_or_else(|| {
                    Failure("Encrypted cookies need the application's encrypter: serve the application, or set a plain cookie.".into())
                })?;
                encrypter
                    .encrypt_string(&format!("{}{value}", cookie_value_prefix(&name, encrypter.key())))
                    .map_err(|error| Failure(error.to_string()))?
            } else {
                value
            };
            let mut cookie = options;
            cookie.insert("name".into(), json!(name));
            cookie.insert("value".into(), json!(value));
            if let Some(expiry) = expiry {
                cookie.insert("expiry".into(), json!(expiry));
            }
            Ok(b.session().add_cookie(Value::Object(cookie)).await?)
        })
    }

    /// Delete the cookie.
    pub fn delete_cookie(self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.step(move |b| async move { Ok(b.session().delete_cookie(&name).await?) })
    }

    /// Log in as the user [`DuskBuilder::user`](crate::DuskBuilder::user) names.
    pub fn login(self) -> Self {
        self.step(|b| async move {
            let user = b.shared().user.clone().ok_or("User resolver has not been set.")?;
            Steps::new(b).login_as(user).try_run().await
        })
    }

    /// Log in as the user with this ID, or with this email address, through the login route
    /// [`DuskServiceProvider`](crate::DuskServiceProvider) adds.
    pub fn login_as(self, id: impl std::fmt::Display) -> Self {
        let id = id.to_string();
        self.step(move |b| async move {
            let url = auth_url(&b, &format!("login/{}", encode_path(&id)));
            Ok(b.session().navigate(&b.shared().links.address(&url)).await?)
        })
    }

    /// Log in as `user`.
    pub fn login_as_user<U: laravel::auth::Authenticatable>(self, user: &U) -> Self {
        let id = user_id(user);
        self.login_as(match id {
            Value::String(id) => id,
            id => id.to_string(),
        })
    }

    /// Log out.
    pub fn logout(self) -> Self {
        self.step(|b| async move {
            let url = auth_url(&b, "logout");
            Ok(b.session().navigate(&b.shared().links.address(&url)).await?)
        })
    }

    /// Assert that a user is logged in.
    pub fn assert_authenticated(self) -> Self {
        self.step(|b| async move {
            let user = current_user_info(&b).await?;
            ensure(!is_empty(&user), || "The user is not authenticated.".into())
        })
    }

    /// Assert that no user is logged in.
    pub fn assert_guest(self) -> Self {
        self.step(|b| async move {
            let user = current_user_info(&b).await?;
            ensure(is_empty(&user), || "The user is unexpectedly authenticated.".into())
        })
    }

    /// Assert that `user` is logged in.
    pub fn assert_authenticated_as<U: laravel::auth::Authenticatable>(self, user: &U) -> Self {
        let expected = json!({ "id": user_id(user), "className": std::any::type_name::<U>() });
        self.step(move |b| async move {
            let actual = current_user_info(&b).await?;
            ensure(actual == expected, || {
                format!(
                    "The currently authenticated user is not who was expected.\nExpected: {expected}\nActual: {actual}"
                )
            })
        })
    }
}

fn user_id<U: laravel::auth::Authenticatable>(user: &U) -> Value {
    serde_json::to_value(user.auth_id()).unwrap_or(Value::Null)
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

fn encode_path(segment: &str) -> String {
    segment
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~@".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// The URL of one of the routes `DuskServiceProvider` adds.
fn auth_url(b: &Browser, path: &str) -> String {
    let shared = b.shared();
    let prefix = shared.auth_path.trim_matches('/');
    match &shared.auth_domain {
        Some(domain) => {
            let scheme = if shared.links.url.starts_with("https://") {
                "https"
            } else {
                "http"
            };
            format!("{scheme}://{domain}/{prefix}/{path}")
        }
        None => format!("/{prefix}/{path}"),
    }
}

/// The user the `user` route reports, then back to the page the browser was on.
async fn current_user_info(b: &Browser) -> StepResult<Value> {
    let current = b.session().current_url().await?;
    let url = auth_url(b, "user");
    b.session().navigate(&b.shared().links.address(&url)).await?;
    let source = b.session().source().await?;
    b.session().navigate(&current).await?;
    serde_json::from_str(&strip_tags(&source))
        .map_err(|_| Failure(format!("The Dusk user route didn't answer with JSON: {source}")))
}

/// Text without its HTML tags, as PHP's `strip_tags`.
pub(crate) fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

impl Browser {
    /// Every element the selector finds.
    pub async fn elements(&self, selector: &str) -> Vec<Element> {
        self.resolver().all(self.session(), selector).await
    }

    /// The element the selector finds, or `None`.
    pub async fn element(&self, selector: &str) -> Option<Element> {
        self.resolver().find(self.session(), selector).await
    }

    /// The element's value.
    pub async fn value(&self, selector: &str) -> String {
        let result = async {
            let element = self.resolver().find_or_fail(self.session(), selector).await?;
            Ok(element.attribute("value").await?.unwrap_or_default())
        }
        .await;
        self.or_fail(result).await
    }

    /// The element's visible text.
    pub async fn text(&self, selector: &str) -> String {
        let result = async {
            Ok(self
                .resolver()
                .find_or_fail(self.session(), selector)
                .await?
                .text()
                .await?)
        }
        .await;
        self.or_fail(result).await
    }

    /// The element's attribute, or `None` when it has none.
    pub async fn attribute(&self, selector: &str, attribute: &str) -> Option<String> {
        let result = async {
            Ok(self
                .resolver()
                .find_or_fail(self.session(), selector)
                .await?
                .attribute(attribute)
                .await?)
        }
        .await;
        self.or_fail(result).await
    }

    /// Run `script` and return what it returns.
    pub async fn script(&self, script: &str) -> Value {
        let result = self.session().execute(script, Vec::new()).await.map_err(Failure::from);
        self.or_fail(result).await
    }

    /// Run each script and return what each returns.
    pub async fn scripts(&self, scripts: &[&str]) -> Vec<Value> {
        let mut results = Vec::with_capacity(scripts.len());
        for script in scripts {
            results.push(self.script(script).await);
        }
        results
    }

    /// The cookie's decrypted value, or `None` when the browser has no such cookie.
    pub async fn cookie(&self, name: &str) -> Option<String> {
        let result = self.read_cookie(name, true).await;
        self.or_fail(result).await
    }

    /// The cookie's value without decrypting it, or `None`.
    pub async fn plain_cookie(&self, name: &str) -> Option<String> {
        let result = self.read_cookie(name, false).await;
        self.or_fail(result).await
    }

    pub(crate) async fn read_cookie(&self, name: &str, decrypt: bool) -> StepResult<Option<String>> {
        let Some(cookie) = self.session().cookie(name).await? else {
            return Ok(None);
        };
        let value = raw_url_decode(cookie.get("value").and_then(Value::as_str).unwrap_or_default());
        if !decrypt {
            return Ok(Some(value));
        }
        let encrypter = self.shared().encrypter.as_ref().ok_or_else(|| {
            Failure(
                "Encrypted cookies need the application's encrypter: serve the application, or read a plain cookie."
                    .into(),
            )
        })?;
        let decrypted = encrypter
            .decrypt_string(&value)
            .map_err(|error| Failure(format!("The cookie [{name}] couldn't be decrypted: {error}")))?;
        let prefix = cookie_value_prefix(name, encrypter.key());
        Ok(Some(
            decrypted
                .strip_prefix(prefix.as_str())
                .map_or(decrypted.clone(), str::to_owned),
        ))
    }

    /// Whether a visible link's text contains `link`.
    pub async fn see_link(&self, link: &str) -> bool {
        let result = see_link(self, link).await;
        self.or_fail(result).await
    }
}

pub(crate) async fn see_link(b: &Browser, link: &str) -> StepResult<bool> {
    let script = find_link_script("return matching.length > 0 && matching.some(visible);");
    Ok(b.session()
        .execute(&script, vec![json!(b.format("a")), json!(link)])
        .await?
        == json!(true))
}

forward! {
    click_link(link: impl Into<String>);
    click_link_in(link: impl Into<String>, element: impl Into<String>);
    set_value(selector: impl Into<String>, value: impl Into<String>);
    type_(field: impl Into<String>, value: impl Into<String>);
    type_slowly(field: impl Into<String>, value: impl Into<String>);
    type_slowly_with_pause(field: impl Into<String>, value: impl Into<String>, pause: u64);
    append(field: impl Into<String>, value: impl Into<String>);
    append_slowly(field: impl Into<String>, value: impl Into<String>);
    append_slowly_with_pause(field: impl Into<String>, value: impl Into<String>, pause: u64);
    clear(field: impl Into<String>);
    select(field: impl Into<String>, value: impl Into<String>);
    select_random(field: impl Into<String>);
    radio(field: impl Into<String>, value: impl Into<String>);
    check(field: impl Into<String>);
    check_value(field: impl Into<String>, value: impl Into<String>);
    uncheck(field: impl Into<String>);
    uncheck_value(field: impl Into<String>, value: impl Into<String>);
    attach(field: impl Into<String>, path: impl AsRef<Path>);
    press(button: impl Into<String>);
    press_and_wait_for(button: impl Into<String>);
    press_and_wait_for_seconds(button: impl Into<String>, seconds: u64);
    drag(from: impl Into<String>, to: impl Into<String>);
    drag_up(selector: impl Into<String>, offset: i64);
    drag_down(selector: impl Into<String>, offset: i64);
    drag_left(selector: impl Into<String>, offset: i64);
    drag_right(selector: impl Into<String>, offset: i64);
    drag_offset(selector: impl Into<String>, x: i64, y: i64);
    accept_dialog();
    type_in_dialog(value: impl Into<String>);
    dismiss_dialog();
    move_mouse(x: i64, y: i64);
    mouseover(selector: impl Into<String>);
    click_at_point(x: i64, y: i64);
    click_at_xpath(expression: impl Into<String>);
    click_when_enabled(selector: impl Into<String>);
    click_when_visible(selector: impl Into<String>);
    release_mouse();
    with_keyboard(keyboard: impl FnOnce(Keyboard) -> Keyboard + Send + 'static);
    set_cookie(name: impl Into<String>, value: impl Into<String>);
    set_plain_cookie(name: impl Into<String>, value: impl Into<String>);
    add_cookie(name: impl Into<String>, value: impl Into<String>, expiry: Option<i64>, options: Map<String, Value>, encrypt: bool);
    delete_cookie(name: impl Into<String>);
    login();
    login_as(id: impl std::fmt::Display);
    logout();
    assert_authenticated();
    assert_guest();
}

impl Browser {
    /// Start a chain with [`Steps::keys`].
    pub fn keys<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, selector: impl Into<String>, keys: I) -> Steps {
        self.steps().keys(selector, keys)
    }

    /// Start a chain with [`Steps::select_many`].
    pub fn select_many<I: IntoIterator<Item = S>, S: Into<String>>(
        &self,
        field: impl Into<String>,
        values: I,
    ) -> Steps {
        self.steps().select_many(field, values)
    }

    /// Start a chain with [`Steps::click`].
    pub fn click<'a>(&self, selector: impl Into<Option<&'a str>>) -> Steps {
        self.steps().click(selector)
    }

    /// Start a chain with [`Steps::click_and_hold`].
    pub fn click_and_hold<'a>(&self, selector: impl Into<Option<&'a str>>) -> Steps {
        self.steps().click_and_hold(selector)
    }

    /// Start a chain with [`Steps::double_click`].
    pub fn double_click<'a>(&self, selector: impl Into<Option<&'a str>>) -> Steps {
        self.steps().double_click(selector)
    }

    /// Start a chain with [`Steps::right_click`].
    pub fn right_click<'a>(&self, selector: impl Into<Option<&'a str>>) -> Steps {
        self.steps().right_click(selector)
    }

    /// Start a chain with [`Steps::control_click`].
    pub fn control_click<'a>(&self, selector: impl Into<Option<&'a str>>) -> Steps {
        self.steps().control_click(selector)
    }

    /// Start a chain with [`Steps::login_as_user`].
    pub fn login_as_user<U: laravel::auth::Authenticatable>(&self, user: &U) -> Steps {
        self.steps().login_as_user(user)
    }

    /// Start a chain with [`Steps::assert_authenticated_as`].
    pub fn assert_authenticated_as<U: laravel::auth::Authenticatable>(&self, user: &U) -> Steps {
        self.steps().assert_authenticated_as(user)
    }

    /// Start a chain with [`Steps::then`].
    pub fn then<F, Fut>(&self, callback: F) -> Steps
    where
        F: FnOnce(Browser) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        self.steps().then(callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_prefixes_match_laravel() {
        // Laravel's CookieValuePrefix::create('name', 'key'): sha1 HMAC of "namev2"...
        assert_eq!(
            cookie_value_prefix("name", b"key"),
            format!("{}|", {
                let mut mac = <hmac::Hmac<sha1::Sha1> as KeyInit>::new_from_slice(b"key").unwrap();
                mac.update(b"namev2");
                hex::encode(mac.finalize().into_bytes())
            })
        );
        assert_eq!(cookie_value_prefix("name", b"key").len(), 41);
    }

    #[test]
    fn values_are_raw_url_decoded() {
        assert_eq!(raw_url_decode("eyJpdiI6%3D%3D"), "eyJpdiI6==");
        assert_eq!(raw_url_decode("a+b%2"), "a+b%2");
    }

    #[test]
    fn tags_are_stripped() {
        assert_eq!(
            strip_tags("<html><body><pre>{\"id\":1}</pre></body></html>"),
            "{\"id\":1}"
        );
        assert_eq!(strip_tags("[]"), "[]");
    }

    #[test]
    fn keyboards_press_and_release() {
        let keyboard = Keyboard::default()
            .press("{shift}")
            .type_(["ab"])
            .release("{shift}")
            .pause(10);
        assert_eq!(keyboard.actions.len(), 7);
        assert_eq!(keyboard.actions[0], json!({ "type": "keyDown", "value": "\u{E008}" }));
        assert_eq!(keyboard.actions[6], json!({ "type": "pause", "duration": 10 }));
    }

    #[test]
    fn random_indexes_stay_in_range() {
        for _ in 0..50 {
            assert!(random_index(3) < 3);
        }
    }

    #[test]
    fn ids_are_escaped_in_paths() {
        assert_eq!(encode_path("taylor@laravel.com"), "taylor@laravel.com");
        assert_eq!(encode_path("a b/c"), "a%20b%2Fc");
    }
}
