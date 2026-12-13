//! Waiting, after Dusk's `WaitsForElements`.

use std::future::Future;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::browser::{Browser, Failure, StepResult, Steps, forward};

/// Call `callback` every `interval` milliseconds until it returns `true`, for up to `seconds`.
/// An error from `callback` counts as `false`. `message` may hold `%s` for the seconds, as Dusk's
/// messages do; without one, the message is "Waited {seconds} seconds for callback.".
///
/// # Errors
///
/// Fails with the message when time runs out.
pub async fn wait_using<F, Fut>(
    browser: &Browser,
    seconds: u64,
    interval: u64,
    message: Option<String>,
    callback: F,
) -> StepResult
where
    F: Fn(Browser) -> Fut,
    Fut: Future<Output = StepResult<bool>>,
{
    if browser.shared().pause_before_waiting {
        tokio::time::sleep(Duration::from_millis(interval)).await;
    }
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        if matches!(callback(browser.clone()).await, Ok(true)) {
            return Ok(());
        }
        if Instant::now() >= end {
            break;
        }
        tokio::time::sleep(Duration::from_millis(interval)).await;
    }
    Err(Failure(match message {
        Some(message) => message.replace("%s", &seconds.to_string()).replace("%%", "%"),
        None => format!("Waited {seconds} seconds for callback."),
    }))
}

fn escape_percent(message: &str) -> String {
    message.replace('%', "%%")
}

fn time_out_message(message: &str, expected: &str) -> String {
    format!("{message} [{}].", escape_percent(expected))
}

/// A token for `wait_for_reload`, unique enough for one page.
fn random_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("dusk{nanos:x}")
}

impl Steps {
    /// Wait for `selector`, then run `steps` inside it.
    pub fn when_available(
        self,
        selector: impl Into<String>,
        steps: impl FnOnce(Steps) -> Steps + Send + 'static,
    ) -> Self {
        let selector = selector.into();
        self.wait_for(selector.clone()).within(selector, steps)
    }

    /// Run a wait of your own. See [`wait_using`].
    pub fn wait_using<F, Fut>(self, seconds: u64, interval: u64, message: Option<String>, callback: F) -> Self
    where
        F: Fn(Browser) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = StepResult<bool>> + Send + 'static,
    {
        self.step(move |b| async move { wait_using(&b, seconds, interval, message, callback).await })
    }

    fn wait<F, Fut>(self, message: Option<String>, callback: F) -> Self
    where
        F: Fn(Browser) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = StepResult<bool>> + Send + 'static,
    {
        self.step(move |b| async move {
            let seconds = b.default_wait_seconds();
            wait_using(&b, seconds, 100, message, callback).await
        })
    }

    /// Wait for the element to be visible.
    pub fn wait_for(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        let message = time_out_message("Waited %s seconds for selector", &selector);
        self.wait(Some(message), move |b| {
            let selector = selector.clone();
            async move {
                Ok(b.resolver()
                    .find_or_fail(b.session(), &selector)
                    .await?
                    .is_displayed()
                    .await?)
            }
        })
    }

    /// Wait for the element to be on the page, visible or not.
    pub fn wait_until_present(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        let message = time_out_message("Waited %s seconds for presence of selector", &selector);
        self.wait(Some(message), move |b| {
            let selector = selector.clone();
            async move { Ok(b.resolver().find(b.session(), &selector).await.is_some()) }
        })
    }

    /// Wait for the element to be hidden or removed.
    pub fn wait_until_missing(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        let message = time_out_message("Waited %s seconds for removal of selector", &selector);
        self.wait(Some(message), move |b| {
            let selector = selector.clone();
            async move {
                match b.resolver().find_or_fail(b.session(), &selector).await {
                    Ok(element) => Ok(!element.is_displayed().await?),
                    Err(error) if error.is_no_such_element() => Ok(true),
                    Err(error) => Err(error.into()),
                }
            }
        })
    }

    /// Wait for `text` to leave the page.
    pub fn wait_until_missing_text(self, text: impl Into<String>) -> Self {
        let text = text.into();
        let message = time_out_message("Waited %s seconds for removal of text", &text);
        self.wait(Some(message), move |b| {
            let text = text.clone();
            async move {
                Ok(!b
                    .resolver()
                    .find_or_fail(b.session(), "")
                    .await?
                    .text()
                    .await?
                    .contains(&text))
            }
        })
    }

    fn wait_for_text_inner(self, text: String, ignore_case: bool) -> Self {
        let message = time_out_message("Waited %s seconds for text", &text);
        self.wait(Some(message), move |b| {
            let text = text.clone();
            async move {
                let page = b.resolver().find_or_fail(b.session(), "").await?.text().await?;
                Ok(if ignore_case {
                    page.to_lowercase().contains(&text.to_lowercase())
                } else {
                    page.contains(&text)
                })
            }
        })
    }

    /// Wait for the page to show `text`.
    pub fn wait_for_text(self, text: impl Into<String>) -> Self {
        self.wait_for_text_inner(text.into(), false)
    }

    /// Wait for the page to show `text`, ignoring case.
    pub fn wait_for_text_ignoring_case(self, text: impl Into<String>) -> Self {
        self.wait_for_text_inner(text.into(), true)
    }

    fn wait_for_text_in_inner(self, selector: String, text: String, ignore_case: bool) -> Self {
        let message = format!(
            "Waited %s seconds for text \"{}\" in selector {selector}",
            escape_percent(&text)
        );
        self.wait(Some(message), move |b| {
            let (selector, text) = (selector.clone(), text.clone());
            async move {
                crate::assertions::see_in(&b, &selector, &text, ignore_case)
                    .await
                    .map(|()| true)
            }
        })
    }

    /// Wait for the element to show `text`.
    pub fn wait_for_text_in(self, selector: impl Into<String>, text: impl Into<String>) -> Self {
        self.wait_for_text_in_inner(selector.into(), text.into(), false)
    }

    /// Wait for the element to show `text`, ignoring case.
    pub fn wait_for_text_in_ignoring_case(self, selector: impl Into<String>, text: impl Into<String>) -> Self {
        self.wait_for_text_in_inner(selector.into(), text.into(), true)
    }

    /// Wait for the element's attribute to be `value`.
    pub fn wait_for_attribute_in(
        self,
        selector: impl Into<String>,
        attribute: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let (selector, attribute, value) = (selector.into(), attribute.into(), value.into());
        let message = format!(
            "Waited %s seconds for attribute [{attribute}] with value \"{}\" in selector {selector}",
            escape_percent(&value)
        );
        self.wait(Some(message), move |b| {
            let (selector, attribute, value) = (selector.clone(), attribute.clone(), value.clone());
            async move {
                crate::assertions::attribute_is(&b, &selector, &attribute, &value)
                    .await
                    .map(|()| true)
            }
        })
    }

    /// Wait for a visible link whose text contains `link`.
    pub fn wait_for_link(self, link: impl Into<String>) -> Self {
        let link = link.into();
        let message = time_out_message("Waited %s seconds for link", &link);
        self.wait(Some(message), move |b| {
            let link = link.clone();
            async move { crate::interactions::see_link(&b, &link).await }
        })
    }

    /// Wait for the `input`, `textarea`, or `select` named `field` to be visible.
    pub fn wait_for_input(self, field: impl Into<String>) -> Self {
        let field = field.into();
        self.wait_for(format!(
            "input[name='{field}'], textarea[name='{field}'], select[name='{field}']"
        ))
    }

    /// Wait for the browser to be at `path`, or at the full URL `path` without its query string.
    pub fn wait_for_location(self, path: impl Into<String>) -> Self {
        let path = path.into();
        let message = time_out_message("Waited %s seconds for location", &path);
        let script = if path.starts_with("http://") || path.starts_with("https://") {
            format!("`${{location.protocol}}//${{location.host}}${{location.pathname}}` == '{path}'")
        } else {
            format!("window.location.pathname == '{path}'")
        };
        self.wait_until_with_message(script, Some(message))
    }

    /// Wait for the browser to be at the path of `url`, a link from `laravel::url::route`.
    pub fn wait_for_route(self, url: impl Into<String>) -> Self {
        let url = url.into();
        let path = url::Url::parse(&url).map_or(url, |parsed| parsed.path().to_owned());
        self.wait_for_location(path)
    }

    /// Wait for the element to be enabled.
    pub fn wait_until_enabled(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        let message = time_out_message("Waited %s seconds for element to be enabled", &selector);
        self.wait(Some(message), move |b| {
            let selector = selector.clone();
            async move {
                Ok(b.resolver()
                    .find_or_fail(b.session(), &selector)
                    .await?
                    .is_enabled()
                    .await?)
            }
        })
    }

    /// Wait for the element to be disabled.
    pub fn wait_until_disabled(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        let message = time_out_message("Waited %s seconds for element to be disabled", &selector);
        self.wait(Some(message), move |b| {
            let selector = selector.clone();
            async move {
                Ok(!b
                    .resolver()
                    .find_or_fail(b.session(), &selector)
                    .await?
                    .is_enabled()
                    .await?)
            }
        })
    }

    /// Wait for the JavaScript expression to be truthy.
    pub fn wait_until(self, script: impl Into<String>) -> Self {
        self.wait_until_with_message(script, None)
    }

    /// Wait for the JavaScript expression to be truthy, failing with `message` when it isn't.
    pub fn wait_until_with_message(self, script: impl Into<String>, message: Option<String>) -> Self {
        let mut script = script.into();
        if !script.starts_with("return ") {
            script = format!("return {script}");
        }
        if !script.ends_with(';') {
            script.push(';');
        }
        self.wait(message, move |b| {
            let script = script.clone();
            async move {
                let value = b.session().execute(&script, Vec::new()).await?;
                Ok(match value {
                    serde_json::Value::Null => false,
                    serde_json::Value::Bool(value) => value,
                    serde_json::Value::Number(number) => number.as_f64() != Some(0.0),
                    serde_json::Value::String(text) => !text.is_empty() && text != "0",
                    _ => true,
                })
            }
        })
    }

    fn wait_until_vue_inner(
        self,
        key: String,
        value: serde_json::Value,
        component: Option<String>,
        equal: bool,
    ) -> Self {
        self.wait(None, move |b| {
            let (key, value, component) = (key.clone(), value.clone(), component.clone());
            async move {
                let actual = crate::assertions::vue_attribute(&b, component.as_deref(), &key).await?;
                Ok(crate::assertions::loosely_equal(&value, &actual) == equal)
            }
        })
    }

    /// Wait for the Vue component's data at `key` to be `value`.
    pub fn wait_until_vue<'a>(
        self,
        key: impl Into<String>,
        value: impl serde::Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Self {
        let value = serde_json::to_value(value).unwrap_or_default();
        self.wait_until_vue_inner(key.into(), value, component.into().map(str::to_owned), true)
    }

    /// Wait for the Vue component's data at `key` not to be `value`.
    pub fn wait_until_vue_is_not<'a>(
        self,
        key: impl Into<String>,
        value: impl serde::Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Self {
        let value = serde_json::to_value(value).unwrap_or_default();
        self.wait_until_vue_inner(key.into(), value, component.into().map(str::to_owned), false)
    }

    /// Wait for a dialog to open.
    pub fn wait_for_dialog(self) -> Self {
        self.step(|b| async move {
            let seconds = b.default_wait_seconds();
            let message = format!("Waited {seconds} seconds for dialog.");
            let end = Instant::now() + Duration::from_secs(seconds);
            loop {
                if b.session().alert_text().await.is_ok() {
                    return Ok(());
                }
                if Instant::now() >= end {
                    return Err(Failure(message));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    }

    /// Run `steps`, then wait for the page to reload.
    pub fn wait_for_reload(self, steps: impl FnOnce(Steps) -> Steps + Send + 'static) -> Self {
        self.step(move |b| async move {
            let token = random_token();
            b.session()
                .execute(&format!("window['{token}'] = {{}};"), Vec::new())
                .await?;
            steps(Steps::new(b.clone())).try_run().await?;
            let seconds = b.default_wait_seconds();
            wait_using(
                &b,
                seconds,
                100,
                Some("Waited %s seconds for page reload.".into()),
                move |b| {
                    let token = token.clone();
                    async move {
                        Ok(b.session()
                            .execute(&format!("return typeof window['{token}'] === 'undefined';"), Vec::new())
                            .await?
                            == json!(true))
                    }
                },
            )
            .await
        })
    }

    /// Click the element, or with `None`, wherever the mouse is, then wait for the page to reload.
    pub fn click_and_wait_for_reload<'a>(self, selector: impl Into<Option<&'a str>>) -> Self {
        let selector = selector.into().map(str::to_owned);
        self.wait_for_reload(move |steps| {
            steps.step(move |b| async move { crate::interactions::click_selector(&b, selector.as_deref()).await })
        })
    }

    /// Wait for the event `kind` on the element, or on the page's `body` with `None`. The target may
    /// also be `document` or `window`.
    pub fn wait_for_event<'a>(self, kind: impl Into<String>, target: impl Into<Option<&'a str>>) -> Self {
        let kind = kind.into();
        let target = target.into().map(str::to_owned);
        self.step(move |b| async move {
            let seconds = b.default_wait_seconds();
            let target = match target.as_deref() {
                Some(name @ ("document" | "window")) => json!(name),
                other => b
                    .resolver()
                    .find_or_fail(b.session(), other.unwrap_or_default())
                    .await?
                    .reference(),
            };
            b.session().set_script_timeout(Duration::from_secs(seconds)).await?;
            let script = "var target = arguments[0], done = arguments[2];\
                 if (target === 'document') { target = document; } else if (target === 'window') { target = window; }\
                 target.addEventListener(arguments[1], function () { done(); }, { once: true });";
            match b.session().execute_async(script, vec![target, json!(kind)]).await {
                Ok(_) => Ok(()),
                Err(error) if error.is_script_timeout() => {
                    Err(Failure(format!("Waited {seconds} seconds for event [{kind}].")))
                }
                Err(error) => Err(error.into()),
            }
        })
    }
}

impl Browser {
    /// Start a chain with [`Steps::wait_using`].
    pub fn wait_using<F, Fut>(&self, seconds: u64, interval: u64, message: Option<String>, callback: F) -> Steps
    where
        F: Fn(Browser) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = StepResult<bool>> + Send + 'static,
    {
        self.steps().wait_using(seconds, interval, message, callback)
    }

    /// Start a chain with [`Steps::wait_until_vue`].
    pub fn wait_until_vue<'a>(
        &self,
        key: impl Into<String>,
        value: impl serde::Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Steps {
        self.steps().wait_until_vue(key, value, component)
    }

    /// Start a chain with [`Steps::wait_until_vue_is_not`].
    pub fn wait_until_vue_is_not<'a>(
        &self,
        key: impl Into<String>,
        value: impl serde::Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Steps {
        self.steps().wait_until_vue_is_not(key, value, component)
    }

    /// Start a chain with [`Steps::click_and_wait_for_reload`].
    pub fn click_and_wait_for_reload<'a>(&self, selector: impl Into<Option<&'a str>>) -> Steps {
        self.steps().click_and_wait_for_reload(selector)
    }

    /// Start a chain with [`Steps::wait_for_event`].
    pub fn wait_for_event<'a>(&self, kind: impl Into<String>, target: impl Into<Option<&'a str>>) -> Steps {
        self.steps().wait_for_event(kind, target)
    }
}

forward! {
    when_available(selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    wait_for(selector: impl Into<String>);
    wait_until_present(selector: impl Into<String>);
    wait_until_missing(selector: impl Into<String>);
    wait_until_missing_text(text: impl Into<String>);
    wait_for_text(text: impl Into<String>);
    wait_for_text_ignoring_case(text: impl Into<String>);
    wait_for_text_in(selector: impl Into<String>, text: impl Into<String>);
    wait_for_text_in_ignoring_case(selector: impl Into<String>, text: impl Into<String>);
    wait_for_attribute_in(selector: impl Into<String>, attribute: impl Into<String>, value: impl Into<String>);
    wait_for_link(link: impl Into<String>);
    wait_for_input(field: impl Into<String>);
    wait_for_location(path: impl Into<String>);
    wait_for_route(url: impl Into<String>);
    wait_until_enabled(selector: impl Into<String>);
    wait_until_disabled(selector: impl Into<String>);
    wait_until(script: impl Into<String>);
    wait_until_with_message(script: impl Into<String>, message: Option<String>);
    wait_for_dialog();
    wait_for_reload(steps: impl FnOnce(Steps) -> Steps + Send + 'static);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_escape_percent_signs() {
        assert_eq!(
            time_out_message("Waited %s seconds for text", "100%"),
            "Waited %s seconds for text [100%%]."
        );
        assert_eq!(
            "Waited %s seconds for text [100%%]."
                .replace("%s", "5")
                .replace("%%", "%"),
            "Waited 5 seconds for text [100%]."
        );
    }
}
