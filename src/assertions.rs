//! Assertions, after Dusk's `MakesAssertions` and `MakesUrlAssertions`.

use std::sync::atomic::Ordering;

use serde::Serialize;
use serde_json::Value;

use crate::browser::{Browser, Failure, StepResult, Steps, ensure, forward};
use crate::webdriver::Element;

/// Elements Dusk's `assertValue` works with.
const VALUE_ELEMENTS: [&str; 9] = [
    "textarea", "select", "button", "input", "li", "meter", "option", "param", "progress",
];

fn contains(haystack: &str, needle: &str, ignore_case: bool) -> bool {
    if ignore_case {
        haystack.to_lowercase().contains(&needle.to_lowercase())
    } else {
        haystack.contains(needle)
    }
}

/// Whether two JSON values are equal as PHPUnit's `assertEquals` compares them: numbers by value,
/// and a number or boolean equal to a string that says the same.
pub(crate) fn loosely_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Number(x), Value::String(y)) | (Value::String(y), Value::Number(x)) => {
            y.trim().parse::<f64>().ok() == x.as_f64()
        }
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| loosely_equal(x, y)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, value)| y.get(key).is_some_and(|other| loosely_equal(value, other)))
        }
        _ => a == b,
    }
}

/// `pattern`, where `*` matches anything, matched against all of `text`.
pub(crate) fn wildcard_match(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            match rest.strip_prefix(part) {
                Some(after) => rest = after,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else if let Some(at) = rest.find(part) {
            rest = &rest[at + part.len()..];
        } else {
            return false;
        }
    }
    true
}

async fn element_text(b: &Browser, selector: &str) -> StepResult<(String, String)> {
    let full = b.format(selector);
    let element = b.resolver().find_or_fail(b.session(), selector).await?;
    Ok((full, element.text().await?))
}

pub(crate) async fn see_in(b: &Browser, selector: &str, text: &str, ignore_case: bool) -> StepResult {
    if text.is_empty() {
        return see_nothing_in(b, selector).await;
    }
    let (full, actual) = element_text(b, selector).await?;
    ensure(contains(&actual, text, ignore_case), || {
        format!("Did not see expected text [{text}] within element [{full}].")
    })
}

async fn see_nothing_in(b: &Browser, selector: &str) -> StepResult {
    let (full, actual) = element_text(b, selector).await?;
    ensure(actual.is_empty(), || {
        format!("Did not see expected text [''] within element [{full}].")
    })
}

pub(crate) async fn attribute_is(b: &Browser, selector: &str, attribute: &str, value: &str) -> StepResult {
    let full = b.format(selector);
    let actual = b
        .resolver()
        .find_or_fail(b.session(), selector)
        .await?
        .attribute(attribute)
        .await?;
    let actual = actual.ok_or_else(|| {
        Failure(format!(
            "Did not see expected attribute [{attribute}] within element [{full}]."
        ))
    })?;
    ensure(actual == value, || {
        format!("Expected '{attribute}' attribute [{value}] does not equal actual value [{actual}].")
    })
}

pub(crate) async fn vue_attribute(b: &Browser, component: Option<&str>, key: &str) -> StepResult<Value> {
    let full = b.format(component.unwrap_or_default());
    let script = format!(
        "var el = document.querySelector('{full}');\
         if (typeof el.__vue__ !== 'undefined') return el.__vue__.{key};\
         try {{ var attr = el.__vueParentComponent.ctx.{key}; if (typeof attr !== 'undefined') return attr; }} catch (e) {{}}\
         return el.__vueParentComponent.setupState.{key};"
    );
    Ok(b.session().execute(&script, Vec::new()).await?)
}

async fn input_value(b: &Browser, field: &str) -> StepResult<String> {
    let element = b.resolver().resolve_for_typing(b.session(), field).await?;
    Ok(if matches!(element.tag_name().await?.as_str(), "input" | "textarea") {
        element.attribute("value").await?.unwrap_or_default()
    } else {
        element.text().await?
    })
}

async fn selected(b: &Browser, field: &str, value: &str) -> StepResult<bool> {
    for option in b
        .resolver()
        .resolve_select_options(b.session(), field, &[value.to_owned()])
        .await?
    {
        if option.is_selected().await? {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn value_element(b: &Browser, selector: &str) -> StepResult<(String, Element)> {
    let full = b.format(selector);
    let element = b.resolver().find_or_fail(b.session(), selector).await?;
    let tag = element.tag_name().await?;
    ensure(VALUE_ELEMENTS.contains(&tag.as_str()), || {
        format!("This assertion cannot be used with the element [{full}].")
    })?;
    Ok((full, element))
}

async fn missing(b: &Browser, selector: &str) -> StepResult<bool> {
    match b.resolver().find_or_fail(b.session(), selector).await {
        Ok(element) => Ok(!element.is_displayed().await?),
        Err(error) if error.is_no_such_element() => Ok(true),
        Err(error) => Err(error.into()),
    }
}

async fn is_focused(b: &Browser, field: &str) -> StepResult<bool> {
    let element = b.resolver().resolve_for_field(b.session(), field).await?;
    let active = b.session().active_element().await?;
    Ok(active.id == element.id)
}

fn input_selector(field: &str) -> String {
    format!("input[name='{field}'], textarea[name='{field}'], select[name='{field}']")
}

/// The current URL, parsed.
async fn current_url(b: &Browser) -> StepResult<url::Url> {
    let current = b.session().current_url().await?;
    url::Url::parse(&current).map_err(|error| Failure(format!("The current URL [{current}] isn't valid: {error}")))
}

async fn location_href(b: &Browser) -> StepResult<url::Url> {
    let href = b.session().execute("return window.location.href;", Vec::new()).await?;
    let href = href.as_str().unwrap_or_default().to_owned();
    url::Url::parse(&href).map_err(|error| Failure(format!("The current URL [{href}] isn't valid: {error}")))
}

/// The query string's parameters as PHP's `parse_str` groups them: `tags[]=a&tags[]=b` becomes
/// `tags` with `a` and `b`.
pub(crate) fn query_parameters(url: &url::Url) -> Vec<(String, Vec<String>)> {
    let mut parameters: Vec<(String, Vec<String>)> = Vec::new();
    for (key, value) in url.query_pairs() {
        let name = key.split('[').next().unwrap_or_default().to_owned();
        let array = key.contains('[');
        match parameters.iter_mut().find(|(existing, _)| *existing == name) {
            Some((_, values)) if array => values.push(value.into_owned()),
            Some((_, values)) => *values = vec![value.into_owned()],
            None => parameters.push((name, vec![value.into_owned()])),
        }
    }
    parameters
}

fn port_of(url: &url::Url) -> String {
    url.port().map(|port| port.to_string()).unwrap_or_default()
}

impl Steps {
    /// Assert that the page's title is `title`.
    pub fn assert_title(self, title: impl Into<String>) -> Self {
        let title = title.into();
        self.step(move |b| async move {
            let actual = b.session().title().await?;
            ensure(actual == title, || {
                format!("Expected title [{title}] does not equal actual title [{actual}].")
            })
        })
    }

    /// Assert that the page's title contains `title`.
    pub fn assert_title_contains(self, title: impl Into<String>) -> Self {
        let title = title.into();
        self.step(move |b| async move {
            let actual = b.session().title().await?;
            ensure(actual.contains(&title), || {
                format!("Did not see expected text [{title}] within title [{actual}].")
            })
        })
    }

    fn cookie_assertion(
        self,
        name: String,
        decrypt: bool,
        check: impl FnOnce(&str, Option<String>) -> StepResult + Send + 'static,
    ) -> Self {
        self.step(move |b| async move {
            let cookie = b.read_cookie(&name, decrypt).await?;
            check(&name, cookie)
        })
    }

    /// Assert that the browser has the encrypted cookie.
    pub fn assert_has_cookie(self, name: impl Into<String>) -> Self {
        self.cookie_assertion(name.into(), true, |name, cookie| {
            ensure(cookie.is_some(), || format!("Did not find expected cookie [{name}]."))
        })
    }

    /// Assert that the browser has the plain cookie.
    pub fn assert_has_plain_cookie(self, name: impl Into<String>) -> Self {
        self.cookie_assertion(name.into(), false, |name, cookie| {
            ensure(cookie.is_some(), || format!("Did not find expected cookie [{name}]."))
        })
    }

    /// Assert that the browser doesn't have the encrypted cookie.
    pub fn assert_cookie_missing(self, name: impl Into<String>) -> Self {
        self.cookie_assertion(name.into(), true, |name, cookie| {
            ensure(cookie.is_none(), || format!("Found unexpected cookie [{name}]."))
        })
    }

    /// Assert that the browser doesn't have the plain cookie.
    pub fn assert_plain_cookie_missing(self, name: impl Into<String>) -> Self {
        self.cookie_assertion(name.into(), false, |name, cookie| {
            ensure(cookie.is_none(), || format!("Found unexpected cookie [{name}]."))
        })
    }

    /// Assert that the encrypted cookie has `value`.
    pub fn assert_cookie_value(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let value = value.into();
        self.cookie_assertion(name.into(), true, move |name, cookie| {
            let actual = cookie.unwrap_or_default();
            ensure(actual == value, || {
                format!("Cookie [{name}] had value [{actual}], but expected [{value}].")
            })
        })
    }

    /// Assert that the plain cookie has `value`.
    pub fn assert_plain_cookie_value(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let value = value.into();
        self.cookie_assertion(name.into(), false, move |name, cookie| {
            let actual = cookie.unwrap_or_default();
            ensure(actual == value, || {
                format!("Cookie [{name}] had value [{actual}], but expected [{value}].")
            })
        })
    }

    /// Assert that the page shows `text`.
    pub fn assert_see(self, text: impl Into<String>) -> Self {
        self.assert_see_in("", text)
    }

    /// Assert that the page shows `text`, ignoring case.
    pub fn assert_see_ignoring_case(self, text: impl Into<String>) -> Self {
        self.assert_see_in_ignoring_case("", text)
    }

    /// Assert that the page doesn't show `text`.
    pub fn assert_dont_see(self, text: impl Into<String>) -> Self {
        self.assert_dont_see_in("", text)
    }

    /// Assert that the page doesn't show `text`, ignoring case.
    pub fn assert_dont_see_ignoring_case(self, text: impl Into<String>) -> Self {
        self.assert_dont_see_in_ignoring_case("", text)
    }

    /// Assert that the element shows `text`.
    pub fn assert_see_in(self, selector: impl Into<String>, text: impl Into<String>) -> Self {
        let (selector, text) = (selector.into(), text.into());
        self.step(move |b| async move { see_in(&b, &selector, &text, false).await })
    }

    /// Assert that the element shows `text`, ignoring case.
    pub fn assert_see_in_ignoring_case(self, selector: impl Into<String>, text: impl Into<String>) -> Self {
        let (selector, text) = (selector.into(), text.into());
        self.step(move |b| async move { see_in(&b, &selector, &text, true).await })
    }

    fn dont_see_in(self, selector: String, text: String, ignore_case: bool) -> Self {
        self.step(move |b| async move {
            let (full, actual) = element_text(&b, &selector).await?;
            ensure(!contains(&actual, &text, ignore_case), || {
                format!("Saw unexpected text [{text}] within element [{full}].")
            })
        })
    }

    /// Assert that the element doesn't show `text`.
    pub fn assert_dont_see_in(self, selector: impl Into<String>, text: impl Into<String>) -> Self {
        self.dont_see_in(selector.into(), text.into(), false)
    }

    /// Assert that the element doesn't show `text`, ignoring case.
    pub fn assert_dont_see_in_ignoring_case(self, selector: impl Into<String>, text: impl Into<String>) -> Self {
        self.dont_see_in(selector.into(), text.into(), true)
    }

    /// Assert that the element shows some text.
    pub fn assert_see_anything_in(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let (full, actual) = element_text(&b, &selector).await?;
            ensure(!actual.is_empty(), || {
                format!("Saw unexpected text [''] within element [{full}].")
            })
        })
    }

    /// Assert that the element shows no text.
    pub fn assert_see_nothing_in(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move { see_nothing_in(&b, &selector).await })
    }

    /// Assert that the selector finds exactly `expected` elements.
    pub fn assert_count(self, selector: impl Into<String>, expected: usize) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let actual = b.resolver().all(b.session(), &selector).await.len();
            ensure(actual == expected, || {
                format!(
                    "Expected element [{}] exactly {expected} times, but found it {actual} times.",
                    b.format(&selector)
                )
            })
        })
    }

    /// Assert that the JavaScript expression returns `true`.
    pub fn assert_script(self, expression: impl Into<String>) -> Self {
        self.assert_script_is(expression, true)
    }

    /// Assert that the JavaScript expression returns `expected`.
    pub fn assert_script_is(self, expression: impl Into<String>, expected: impl Serialize) -> Self {
        let mut expression = expression.into();
        if !expression.starts_with("return ") {
            expression = format!("return {expression}");
        }
        let expected = serde_json::to_value(expected).unwrap_or(Value::Null);
        self.step(move |b| async move {
            let actual = b.session().execute(&expression, Vec::new()).await?;
            ensure(loosely_equal(&expected, &actual), || {
                format!("JavaScript expression [{expression}] mismatched.\nExpected: {expected}\nActual: {actual}")
            })
        })
    }

    /// Assert that the page's source contains `code`.
    pub fn assert_source_has(self, code: impl Into<String>) -> Self {
        let code = code.into();
        self.step(move |b| async move {
            b.inner.made_source_assertion.store(true, Ordering::SeqCst);
            let source = b.session().source().await?;
            ensure(source.contains(&code), || {
                format!("Did not find expected source code [{code}].")
            })
        })
    }

    /// Assert that the page's source doesn't contain `code`.
    pub fn assert_source_missing(self, code: impl Into<String>) -> Self {
        let code = code.into();
        self.step(move |b| async move {
            b.inner.made_source_assertion.store(true, Ordering::SeqCst);
            let source = b.session().source().await?;
            ensure(!source.contains(&code), || {
                format!("Found unexpected source code [{code}].")
            })
        })
    }

    /// Assert that a visible link's text contains `link`.
    pub fn assert_see_link(self, link: impl Into<String>) -> Self {
        let link = link.into();
        self.step(move |b| async move {
            let seen = crate::interactions::see_link(&b, &link).await?;
            let prefix = b.resolver().prefix;
            ensure(seen, || {
                if prefix.is_empty() {
                    format!("Did not see expected link [{link}].")
                } else {
                    format!("Did not see expected link [{link}] within [{prefix}].")
                }
            })
        })
    }

    /// Assert that no visible link's text contains `link`.
    pub fn assert_dont_see_link(self, link: impl Into<String>) -> Self {
        let link = link.into();
        self.step(move |b| async move {
            let seen = crate::interactions::see_link(&b, &link).await?;
            let prefix = b.resolver().prefix;
            ensure(!seen, || {
                if prefix.is_empty() {
                    format!("Saw unexpected link [{link}].")
                } else {
                    format!("Saw unexpected link [{link}] within [{prefix}].")
                }
            })
        })
    }

    /// Assert that the field's value is `value`.
    pub fn assert_input_value(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            let actual = input_value(&b, &field).await?;
            ensure(actual == value, || {
                format!("Expected value [{value}] for the [{field}] input does not equal the actual value [{actual}].")
            })
        })
    }

    /// Assert that the field's value isn't `value`.
    pub fn assert_input_value_is_not(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            let actual = input_value(&b, &field).await?;
            ensure(actual != value, || {
                format!("Value [{value}] for the [{field}] input should not equal the actual value.")
            })
        })
    }

    /// Assert that the page has an `input`, `textarea`, or `select` named `field`.
    pub fn assert_input_present(self, field: impl Into<String>) -> Self {
        self.assert_present(input_selector(&field.into()))
    }

    /// Assert that the page has no visible `input`, `textarea`, or `select` named `field`.
    pub fn assert_input_missing(self, field: impl Into<String>) -> Self {
        self.assert_missing(input_selector(&field.into()))
    }

    fn checked_assertion(self, field: String, value: Option<String>, expected: bool) -> Self {
        self.step(move |b| async move {
            let element = b
                .resolver()
                .resolve_for_checking(b.session(), Some(&field), value.as_deref())
                .await?;
            let checked = element.is_selected().await?;
            ensure(checked == expected, || {
                if expected {
                    format!("Expected checkbox [{field}] to be checked, but it wasn't.")
                } else {
                    format!("Checkbox [{field}] was unexpectedly checked.")
                }
            })
        })
    }

    /// Assert that the checkbox is checked.
    pub fn assert_checked(self, field: impl Into<String>) -> Self {
        self.checked_assertion(field.into(), None, true)
    }

    /// Assert that the checkbox with `value` is checked.
    pub fn assert_checked_value(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.checked_assertion(field.into(), Some(value.into()), true)
    }

    /// Assert that the checkbox isn't checked.
    pub fn assert_not_checked(self, field: impl Into<String>) -> Self {
        self.checked_assertion(field.into(), None, false)
    }

    /// Assert that the checkbox with `value` isn't checked.
    pub fn assert_not_checked_value(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.checked_assertion(field.into(), Some(value.into()), false)
    }

    /// Assert that the checkbox is indeterminate.
    pub fn assert_indeterminate(self, field: impl Into<String>) -> Self {
        let field = field.into();
        self.checked_assertion(field.clone(), None, false)
            .step(move |b| async move {
                let indeterminate = b
                    .resolver()
                    .find_or_fail(b.session(), &field)
                    .await?
                    .attribute("indeterminate")
                    .await?;
                ensure(indeterminate.as_deref() == Some("true"), || {
                    format!("Checkbox [{field}] was not in indeterminate state.")
                })
            })
    }

    /// Assert that the radio button with `value` is selected.
    pub fn assert_radio_selected(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            let element = b
                .resolver()
                .resolve_for_radio_selection(b.session(), &field, Some(&value))
                .await?;
            ensure(element.is_selected().await?, || {
                format!("Expected radio [{field}] to be selected, but it wasn't.")
            })
        })
    }

    /// Assert that the radio button with `value`, or the radio button `field` is when it's an ID,
    /// isn't selected.
    pub fn assert_radio_not_selected<'a>(self, field: impl Into<String>, value: impl Into<Option<&'a str>>) -> Self {
        let field = field.into();
        let value = value.into().map(str::to_owned);
        self.step(move |b| async move {
            let element = b
                .resolver()
                .resolve_for_radio_selection(b.session(), &field, value.as_deref())
                .await?;
            ensure(!element.is_selected().await?, || {
                format!("Radio [{field}] was unexpectedly selected.")
            })
        })
    }

    /// Assert that the option with `value` is selected in the `select`.
    pub fn assert_selected(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            ensure(selected(&b, &field, &value).await?, || {
                format!("Expected value [{value}] to be selected for [{field}], but it wasn't.")
            })
        })
    }

    /// Assert that the option with `value` isn't selected in the `select`.
    pub fn assert_not_selected(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        let (field, value) = (field.into(), value.into());
        self.step(move |b| async move {
            ensure(!selected(&b, &field, &value).await?, || {
                format!("Unexpected value [{value}] selected for [{field}].")
            })
        })
    }

    /// Assert that the `select` has options with each of `values`.
    pub fn assert_select_has_options<I: IntoIterator<Item = S>, S: Into<String>>(
        self,
        field: impl Into<String>,
        values: I,
    ) -> Self {
        let field = field.into();
        let values: Vec<String> = values.into_iter().map(Into::into).collect();
        self.step(move |b| async move {
            let options = b
                .resolver()
                .resolve_select_options(b.session(), &field, &values)
                .await?;
            let mut unique = Vec::new();
            for option in options {
                let value = option.attribute("value").await?.unwrap_or_default();
                if !unique.contains(&value) {
                    unique.push(value);
                }
            }
            ensure(unique.len() == values.len(), || {
                format!(
                    "Expected options [{}] for selection field [{field}] to be available.",
                    values.join(",")
                )
            })
        })
    }

    /// Assert that the `select` has no option with any of `values`.
    pub fn assert_select_missing_options<I: IntoIterator<Item = S>, S: Into<String>>(
        self,
        field: impl Into<String>,
        values: I,
    ) -> Self {
        let field = field.into();
        let values: Vec<String> = values.into_iter().map(Into::into).collect();
        self.step(move |b| async move {
            let options = b
                .resolver()
                .resolve_select_options(b.session(), &field, &values)
                .await?;
            ensure(options.is_empty(), || {
                format!(
                    "Unexpected options [{}] for selection field [{field}].",
                    values.join(",")
                )
            })
        })
    }

    /// Assert that the `select` has an option with `value`.
    pub fn assert_select_has_option(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.assert_select_has_options(field, [value.into()])
    }

    /// Assert that the `select` has no option with `value`.
    pub fn assert_select_missing_option(self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.assert_select_missing_options(field, [value.into()])
    }

    /// Assert that the element's `value` is `value`.
    pub fn assert_value(self, selector: impl Into<String>, value: impl Into<String>) -> Self {
        let (selector, value) = (selector.into(), value.into());
        self.step(move |b| async move {
            let (full, element) = value_element(&b, &selector).await?;
            let actual = element.attribute("value").await?.unwrap_or_default();
            ensure(actual == value, || {
                format!("Did not see expected value [{value}] within element [{full}].")
            })
        })
    }

    /// Assert that the element's `value` isn't `value`.
    pub fn assert_value_is_not(self, selector: impl Into<String>, value: impl Into<String>) -> Self {
        let (selector, value) = (selector.into(), value.into());
        self.step(move |b| async move {
            let (full, element) = value_element(&b, &selector).await?;
            let actual = element.attribute("value").await?.unwrap_or_default();
            ensure(actual != value, || {
                format!("Saw unexpected value [{value}] within element [{full}].")
            })
        })
    }

    /// Assert that the element's attribute is `value`.
    pub fn assert_attribute(
        self,
        selector: impl Into<String>,
        attribute: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let (selector, attribute, value) = (selector.into(), attribute.into(), value.into());
        self.step(move |b| async move { attribute_is(&b, &selector, &attribute, &value).await })
    }

    /// Assert that the element doesn't have the attribute.
    pub fn assert_attribute_missing(self, selector: impl Into<String>, attribute: impl Into<String>) -> Self {
        let (selector, attribute) = (selector.into(), attribute.into());
        self.step(move |b| async move {
            let full = b.format(&selector);
            let actual = b
                .resolver()
                .find_or_fail(b.session(), &selector)
                .await?
                .attribute(&attribute)
                .await?;
            ensure(actual.is_none(), || {
                format!("Saw unexpected attribute [{attribute}] within element [{full}].")
            })
        })
    }

    /// Assert that the element's attribute contains `value`.
    pub fn assert_attribute_contains(
        self,
        selector: impl Into<String>,
        attribute: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let (selector, attribute, value) = (selector.into(), attribute.into(), value.into());
        self.step(move |b| async move {
            let full = b.format(&selector);
            let actual = b
                .resolver()
                .find_or_fail(b.session(), &selector)
                .await?
                .attribute(&attribute)
                .await?
                .ok_or_else(|| {
                    Failure(format!(
                        "Did not see expected attribute [{attribute}] within element [{full}]."
                    ))
                })?;
            ensure(actual.contains(&value), || {
                format!("Attribute '{attribute}' does not contain [{value}]. Full attribute value was [{actual}].")
            })
        })
    }

    /// Assert that the element's attribute doesn't contain `value`, or that it has no such
    /// attribute.
    pub fn assert_attribute_doesnt_contain(
        self,
        selector: impl Into<String>,
        attribute: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let (selector, attribute, value) = (selector.into(), attribute.into(), value.into());
        self.step(move |b| async move {
            let actual = b
                .resolver()
                .find_or_fail(b.session(), &selector)
                .await?
                .attribute(&attribute)
                .await?;
            let Some(actual) = actual else { return Ok(()) };
            ensure(!actual.contains(&value), || {
                format!("Attribute '{attribute}' contains [{value}]. Full attribute value was [{actual}].")
            })
        })
    }

    /// Assert that the element's `aria-` attribute is `value`.
    pub fn assert_aria_attribute(
        self,
        selector: impl Into<String>,
        attribute: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.assert_attribute(selector, format!("aria-{}", attribute.into()), value)
    }

    /// Assert that the element's `data-` attribute is `value`.
    pub fn assert_data_attribute(
        self,
        selector: impl Into<String>,
        attribute: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.assert_attribute(selector, format!("data-{}", attribute.into()), value)
    }

    /// Assert that the element is visible.
    pub fn assert_visible(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let element = b.resolver().find_or_fail(b.session(), &selector).await?;
            ensure(element.is_displayed().await?, || {
                format!("Element [{}] is not visible.", b.format(&selector))
            })
        })
    }

    /// Assert that the element is on the page, visible or not.
    pub fn assert_present(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let found = b.resolver().find(b.session(), &selector).await;
            ensure(found.is_some(), || {
                format!("Element [{}] is not present.", b.format(&selector))
            })
        })
    }

    /// Assert that the element isn't on the page.
    pub fn assert_not_present(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let found = b.resolver().find(b.session(), &selector).await;
            ensure(found.is_none(), || {
                format!("Element [{}] is present.", b.format(&selector))
            })
        })
    }

    /// Assert that the element isn't visible: hidden, or not on the page.
    pub fn assert_missing(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            ensure(missing(&b, &selector).await?, || {
                format!("Saw unexpected element [{}].", b.format(&selector))
            })
        })
    }

    /// Assert that a dialog with `message` is open.
    pub fn assert_dialog_opened(self, message: impl Into<String>) -> Self {
        let message = message.into();
        self.step(move |b| async move {
            let actual = b.session().alert_text().await?;
            ensure(actual == message, || {
                format!("Expected dialog message [{message}] does not equal actual message [{actual}].")
            })
        })
    }

    fn enabled_assertion(self, field: String, expected: bool, button: bool) -> Self {
        self.step(move |b| async move {
            let element = if button {
                b.resolver().resolve_for_button_press(b.session(), &field).await?
            } else {
                b.resolver().resolve_for_field(b.session(), &field).await?
            };
            let kind = if button { "button" } else { "element" };
            let state = if expected { "enabled" } else { "disabled" };
            ensure(element.is_enabled().await? == expected, || {
                format!("Expected {kind} [{field}] to be {state}, but it wasn't.")
            })
        })
    }

    /// Assert that the field is enabled.
    pub fn assert_enabled(self, field: impl Into<String>) -> Self {
        self.enabled_assertion(field.into(), true, false)
    }

    /// Assert that the field is disabled.
    pub fn assert_disabled(self, field: impl Into<String>) -> Self {
        self.enabled_assertion(field.into(), false, false)
    }

    /// Assert that the button is enabled.
    pub fn assert_button_enabled(self, button: impl Into<String>) -> Self {
        self.enabled_assertion(button.into(), true, true)
    }

    /// Assert that the button is disabled.
    pub fn assert_button_disabled(self, button: impl Into<String>) -> Self {
        self.enabled_assertion(button.into(), false, true)
    }

    /// Assert that the field has focus.
    pub fn assert_focused(self, field: impl Into<String>) -> Self {
        let field = field.into();
        self.step(move |b| async move {
            ensure(is_focused(&b, &field).await?, || {
                format!("Expected element [{field}] to be focused, but it wasn't.")
            })
        })
    }

    /// Assert that the field doesn't have focus.
    pub fn assert_not_focused(self, field: impl Into<String>) -> Self {
        let field = field.into();
        self.step(move |b| async move {
            ensure(!is_focused(&b, &field).await?, || {
                format!("Expected element [{field}] not to be focused, but it was.")
            })
        })
    }

    /// Assert that the Vue component's data at `key` is `value`. With `None`, the component is the
    /// one at the current prefix.
    pub fn assert_vue<'a>(
        self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Self {
        let key = key.into();
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        let component = component.into().map(str::to_owned);
        self.step(move |b| async move {
            let actual = vue_attribute(&b, component.as_deref(), &key).await?;
            ensure(loosely_equal(&value, &actual), || {
                format!("Did not see expected value [{value}] at the key [{key}].")
            })
        })
    }

    /// Assert that the Vue component's data at `key` isn't `value`.
    pub fn assert_vue_is_not<'a>(
        self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Self {
        let key = key.into();
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        let component = component.into().map(str::to_owned);
        self.step(move |b| async move {
            let actual = vue_attribute(&b, component.as_deref(), &key).await?;
            ensure(!loosely_equal(&value, &actual), || {
                format!("Saw unexpected value [{value}] at the key [{key}].")
            })
        })
    }

    fn vue_contains(self, key: String, value: Value, component: Option<String>, expected: bool) -> Self {
        self.step(move |b| async move {
            let actual = vue_attribute(&b, component.as_deref(), &key).await?;
            let Value::Array(items) = actual else {
                return Err(Failure(format!("The attribute for key [{key}] is not an array.")));
            };
            let found = items.iter().any(|item| loosely_equal(item, &value));
            ensure(found == expected, || {
                if expected {
                    format!("Failed asserting that an array contains {value}.")
                } else {
                    format!("Failed asserting that an array does not contain {value}.")
                }
            })
        })
    }

    /// Assert that the Vue component's array at `key` contains `value`.
    pub fn assert_vue_contains<'a>(
        self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Self {
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        self.vue_contains(key.into(), value, component.into().map(str::to_owned), true)
    }

    /// Assert that the Vue component's array at `key` doesn't contain `value`.
    pub fn assert_vue_doesnt_contain<'a>(
        self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Self {
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        self.vue_contains(key.into(), value, component.into().map(str::to_owned), false)
    }

    /// Dusk's other name for [`assert_vue_doesnt_contain`](Self::assert_vue_doesnt_contain).
    pub fn assert_vue_does_not_contain<'a>(
        self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Self {
        self.assert_vue_doesnt_contain(key, value, component)
    }

    /// Assert that the current URL, without its query string or fragment, is `url`, where `*`
    /// matches anything.
    pub fn assert_url_is(self, url: impl Into<String>) -> Self {
        let url = url.into();
        self.step(move |b| async move {
            let current = current_url(&b).await?;
            let port = current.port().map(|port| format!(":{port}")).unwrap_or_default();
            let actual = format!(
                "{}://{}{port}{}",
                current.scheme(),
                current.host_str().unwrap_or_default(),
                current.path()
            );
            ensure(wildcard_match(&url, &actual), || {
                format!("Actual URL [{current}] does not equal expected URL [{url}].")
            })
        })
    }

    /// Assert that the current URL's scheme is `scheme`, where `*` matches anything.
    pub fn assert_scheme_is(self, scheme: impl Into<String>) -> Self {
        let scheme = scheme.into();
        self.step(move |b| async move {
            let current = current_url(&b).await?;
            let actual = current.scheme();
            ensure(wildcard_match(&scheme, actual), || {
                format!("Actual scheme [{actual}] does not equal expected scheme [{scheme}].")
            })
        })
    }

    /// Assert that the current URL's scheme isn't `scheme`.
    pub fn assert_scheme_is_not(self, scheme: impl Into<String>) -> Self {
        let scheme = scheme.into();
        self.step(move |b| async move {
            let current = current_url(&b).await?;
            ensure(current.scheme() != scheme, || {
                format!("Scheme [{scheme}] should not equal the actual value.")
            })
        })
    }

    /// Assert that the current URL's host is `host`, where `*` matches anything.
    pub fn assert_host_is(self, host: impl Into<String>) -> Self {
        let host = host.into();
        self.step(move |b| async move {
            let current = current_url(&b).await?;
            let actual = current.host_str().unwrap_or_default();
            ensure(wildcard_match(&host, actual), || {
                format!("Actual host [{actual}] does not equal expected host [{host}].")
            })
        })
    }

    /// Assert that the current URL's host isn't `host`.
    pub fn assert_host_is_not(self, host: impl Into<String>) -> Self {
        let host = host.into();
        self.step(move |b| async move {
            let current = current_url(&b).await?;
            ensure(current.host_str().unwrap_or_default() != host, || {
                format!("Host [{host}] should not equal the actual value.")
            })
        })
    }

    /// Assert that the current URL's port is `port`, where `*` matches anything. A URL on its
    /// scheme's default port has no port, as PHP's `parse_url` reads it.
    pub fn assert_port_is(self, port: impl ToString) -> Self {
        let port = port.to_string();
        self.step(move |b| async move {
            let actual = port_of(&current_url(&b).await?);
            ensure(wildcard_match(&port, &actual), || {
                format!("Actual port [{actual}] does not equal expected port [{port}].")
            })
        })
    }

    /// Assert that the current URL's port isn't `port`.
    pub fn assert_port_is_not(self, port: impl ToString) -> Self {
        let port = port.to_string();
        self.step(move |b| async move {
            let actual = port_of(&current_url(&b).await?);
            ensure(actual != port, || {
                format!("Port [{port}] should not equal the actual value.")
            })
        })
    }

    fn path_assertion(self, path: String, check: fn(&str, &str) -> bool, message: fn(&str, &str) -> String) -> Self {
        self.step(move |b| async move {
            let actual = current_url(&b).await?.path().to_owned();
            ensure(check(&actual, &path), || message(&actual, &path))
        })
    }

    /// Assert that the current path begins with `path`.
    pub fn assert_path_begins_with(self, path: impl Into<String>) -> Self {
        self.path_assertion(
            path.into(),
            |actual, path| actual.starts_with(path),
            |actual, path| format!("Actual path [{actual}] does not begin with expected path [{path}]."),
        )
    }

    /// Assert that the current path ends with `path`.
    pub fn assert_path_ends_with(self, path: impl Into<String>) -> Self {
        self.path_assertion(
            path.into(),
            |actual, path| actual.ends_with(path),
            |actual, path| format!("Actual path [{actual}] does not end with expected path [{path}]."),
        )
    }

    /// Assert that the current path contains `path`.
    pub fn assert_path_contains(self, path: impl Into<String>) -> Self {
        self.path_assertion(
            path.into(),
            |actual, path| actual.contains(path),
            |actual, path| format!("Actual path [{actual}] does not contain the expected string [{path}]."),
        )
    }

    /// Assert that the current path is `path`, where `*` matches anything.
    pub fn assert_path_is(self, path: impl Into<String>) -> Self {
        self.path_assertion(
            path.into(),
            |actual, path| wildcard_match(path, actual),
            |actual, path| format!("Actual path [{actual}] does not equal expected path [{path}]."),
        )
    }

    /// Assert that the current path isn't `path`.
    pub fn assert_path_is_not(self, path: impl Into<String>) -> Self {
        self.path_assertion(
            path.into(),
            |actual, path| actual != path,
            |_, path| format!("Path [{path}] should not equal the actual value."),
        )
    }

    /// Assert that the current path is the path of `url`, a link from `laravel::url::route`.
    /// Dusk's `assertRouteIs` takes a route's name; Laravel for Rust finds routes by their
    /// handlers, so build the link first.
    pub fn assert_route_is(self, url: impl Into<String>) -> Self {
        let url = url.into();
        let path = url::Url::parse(&url).map_or(url, |parsed| parsed.path().to_owned());
        self.assert_path_is(path)
    }

    /// Assert that the query string has the parameter `name`.
    pub fn assert_query_string_has(self, name: impl Into<String>) -> Self {
        self.query_string_has(name.into(), None)
    }

    /// Assert that the query string's parameter `name` is `value`. For an array parameter, such as
    /// `tags[]`, give its values joined with commas.
    pub fn assert_query_string_has_value(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.query_string_has(name.into(), Some(value.into()))
    }

    fn query_string_has(self, name: String, value: Option<String>) -> Self {
        self.step(move |b| async move {
            let current = current_url(&b).await?;
            ensure(current.query().is_some(), || {
                format!("Did not see expected query string in [{current}].")
            })?;
            let parameters = query_parameters(&current);
            let found = parameters.iter().find(|(key, _)| *key == name).ok_or_else(|| {
                Failure(format!(
                    "Did not see expected query string parameter [{name}] in [{current}]."
                ))
            })?;
            if let Some(value) = value {
                let actual = found.1.join(",");
                ensure(actual == value, || {
                    format!("Query string parameter [{name}] had value [{actual}], but expected [{value}].")
                })?;
            }
            Ok(())
        })
    }

    /// Assert that the query string doesn't have the parameter `name`.
    pub fn assert_query_string_missing(self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.step(move |b| async move {
            let current = current_url(&b).await?;
            let found = query_parameters(&current).iter().any(|(key, _)| *key == name);
            ensure(!found, || {
                format!("Found unexpected query string parameter [{name}] in [{current}].")
            })
        })
    }

    /// Assert that the current URL's fragment is `fragment`, where `*` matches anything.
    pub fn assert_fragment_is(self, fragment: impl Into<String>) -> Self {
        let fragment = fragment.into();
        self.step(move |b| async move {
            let actual = location_href(&b).await?.fragment().unwrap_or_default().to_owned();
            ensure(wildcard_match(&fragment, &actual), || {
                format!("Actual fragment [{actual}] does not equal expected fragment [{fragment}].")
            })
        })
    }

    /// Assert that the current URL's fragment begins with `fragment`.
    pub fn assert_fragment_begins_with(self, fragment: impl Into<String>) -> Self {
        let fragment = fragment.into();
        self.step(move |b| async move {
            let actual = location_href(&b).await?.fragment().unwrap_or_default().to_owned();
            ensure(actual.starts_with(&fragment), || {
                format!("Actual fragment [{actual}] does not begin with expected fragment [{fragment}].")
            })
        })
    }

    /// Assert that the current URL's fragment isn't `fragment`.
    pub fn assert_fragment_is_not(self, fragment: impl Into<String>) -> Self {
        let fragment = fragment.into();
        self.step(move |b| async move {
            let actual = location_href(&b).await?.fragment().unwrap_or_default().to_owned();
            ensure(actual != fragment, || {
                format!("Fragment [{fragment}] should not equal the actual value.")
            })
        })
    }
}

impl Browser {
    /// The value of the field: an `input`'s or `textarea`'s value, or another element's text.
    pub async fn input_value(&self, field: &str) -> String {
        let result = input_value(self, field).await;
        self.or_fail(result).await
    }

    /// Whether the option with `value` is selected in the `select`.
    pub async fn selected(&self, field: &str, value: &str) -> bool {
        let result = selected(self, field, value).await;
        self.or_fail(result).await
    }

    /// The Vue component's data at `key`.
    pub async fn vue_attribute(&self, component: Option<&str>, key: &str) -> Value {
        let result = vue_attribute(self, component, key).await;
        self.or_fail(result).await
    }

    /// Start a chain with [`Steps::assert_script_is`].
    pub fn assert_script_is(&self, expression: impl Into<String>, expected: impl Serialize) -> Steps {
        self.steps().assert_script_is(expression, expected)
    }

    /// Start a chain with [`Steps::assert_radio_not_selected`].
    pub fn assert_radio_not_selected<'a>(&self, field: impl Into<String>, value: impl Into<Option<&'a str>>) -> Steps {
        self.steps().assert_radio_not_selected(field, value)
    }

    /// Start a chain with [`Steps::assert_select_has_options`].
    pub fn assert_select_has_options<I: IntoIterator<Item = S>, S: Into<String>>(
        &self,
        field: impl Into<String>,
        values: I,
    ) -> Steps {
        self.steps().assert_select_has_options(field, values)
    }

    /// Start a chain with [`Steps::assert_select_missing_options`].
    pub fn assert_select_missing_options<I: IntoIterator<Item = S>, S: Into<String>>(
        &self,
        field: impl Into<String>,
        values: I,
    ) -> Steps {
        self.steps().assert_select_missing_options(field, values)
    }

    /// Start a chain with [`Steps::assert_vue`].
    pub fn assert_vue<'a>(
        &self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Steps {
        self.steps().assert_vue(key, value, component)
    }

    /// Start a chain with [`Steps::assert_vue_is_not`].
    pub fn assert_vue_is_not<'a>(
        &self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Steps {
        self.steps().assert_vue_is_not(key, value, component)
    }

    /// Start a chain with [`Steps::assert_vue_contains`].
    pub fn assert_vue_contains<'a>(
        &self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Steps {
        self.steps().assert_vue_contains(key, value, component)
    }

    /// Start a chain with [`Steps::assert_vue_doesnt_contain`].
    pub fn assert_vue_doesnt_contain<'a>(
        &self,
        key: impl Into<String>,
        value: impl Serialize,
        component: impl Into<Option<&'a str>>,
    ) -> Steps {
        self.steps().assert_vue_doesnt_contain(key, value, component)
    }
}

forward! {
    assert_title(title: impl Into<String>);
    assert_title_contains(title: impl Into<String>);
    assert_has_cookie(name: impl Into<String>);
    assert_has_plain_cookie(name: impl Into<String>);
    assert_cookie_missing(name: impl Into<String>);
    assert_plain_cookie_missing(name: impl Into<String>);
    assert_cookie_value(name: impl Into<String>, value: impl Into<String>);
    assert_plain_cookie_value(name: impl Into<String>, value: impl Into<String>);
    assert_see(text: impl Into<String>);
    assert_see_ignoring_case(text: impl Into<String>);
    assert_dont_see(text: impl Into<String>);
    assert_dont_see_ignoring_case(text: impl Into<String>);
    assert_see_in(selector: impl Into<String>, text: impl Into<String>);
    assert_see_in_ignoring_case(selector: impl Into<String>, text: impl Into<String>);
    assert_dont_see_in(selector: impl Into<String>, text: impl Into<String>);
    assert_dont_see_in_ignoring_case(selector: impl Into<String>, text: impl Into<String>);
    assert_see_anything_in(selector: impl Into<String>);
    assert_see_nothing_in(selector: impl Into<String>);
    assert_count(selector: impl Into<String>, expected: usize);
    assert_script(expression: impl Into<String>);
    assert_source_has(code: impl Into<String>);
    assert_source_missing(code: impl Into<String>);
    assert_see_link(link: impl Into<String>);
    assert_dont_see_link(link: impl Into<String>);
    assert_input_value(field: impl Into<String>, value: impl Into<String>);
    assert_input_value_is_not(field: impl Into<String>, value: impl Into<String>);
    assert_input_present(field: impl Into<String>);
    assert_input_missing(field: impl Into<String>);
    assert_checked(field: impl Into<String>);
    assert_checked_value(field: impl Into<String>, value: impl Into<String>);
    assert_not_checked(field: impl Into<String>);
    assert_not_checked_value(field: impl Into<String>, value: impl Into<String>);
    assert_indeterminate(field: impl Into<String>);
    assert_radio_selected(field: impl Into<String>, value: impl Into<String>);
    assert_selected(field: impl Into<String>, value: impl Into<String>);
    assert_not_selected(field: impl Into<String>, value: impl Into<String>);
    assert_select_has_option(field: impl Into<String>, value: impl Into<String>);
    assert_select_missing_option(field: impl Into<String>, value: impl Into<String>);
    assert_value(selector: impl Into<String>, value: impl Into<String>);
    assert_value_is_not(selector: impl Into<String>, value: impl Into<String>);
    assert_attribute(selector: impl Into<String>, attribute: impl Into<String>, value: impl Into<String>);
    assert_attribute_missing(selector: impl Into<String>, attribute: impl Into<String>);
    assert_attribute_contains(selector: impl Into<String>, attribute: impl Into<String>, value: impl Into<String>);
    assert_attribute_doesnt_contain(selector: impl Into<String>, attribute: impl Into<String>, value: impl Into<String>);
    assert_aria_attribute(selector: impl Into<String>, attribute: impl Into<String>, value: impl Into<String>);
    assert_data_attribute(selector: impl Into<String>, attribute: impl Into<String>, value: impl Into<String>);
    assert_visible(selector: impl Into<String>);
    assert_present(selector: impl Into<String>);
    assert_not_present(selector: impl Into<String>);
    assert_missing(selector: impl Into<String>);
    assert_dialog_opened(message: impl Into<String>);
    assert_enabled(field: impl Into<String>);
    assert_disabled(field: impl Into<String>);
    assert_button_enabled(button: impl Into<String>);
    assert_button_disabled(button: impl Into<String>);
    assert_focused(field: impl Into<String>);
    assert_not_focused(field: impl Into<String>);
    assert_url_is(url: impl Into<String>);
    assert_scheme_is(scheme: impl Into<String>);
    assert_scheme_is_not(scheme: impl Into<String>);
    assert_host_is(host: impl Into<String>);
    assert_host_is_not(host: impl Into<String>);
    assert_port_is(port: impl ToString);
    assert_port_is_not(port: impl ToString);
    assert_path_begins_with(path: impl Into<String>);
    assert_path_ends_with(path: impl Into<String>);
    assert_path_contains(path: impl Into<String>);
    assert_path_is(path: impl Into<String>);
    assert_path_is_not(path: impl Into<String>);
    assert_route_is(url: impl Into<String>);
    assert_query_string_has(name: impl Into<String>);
    assert_query_string_has_value(name: impl Into<String>, value: impl Into<String>);
    assert_query_string_missing(name: impl Into<String>);
    assert_fragment_is(fragment: impl Into<String>);
    assert_fragment_begins_with(fragment: impl Into<String>);
    assert_fragment_is_not(fragment: impl Into<String>);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wildcards_match_anything() {
        assert!(wildcard_match("/users/*", "/users/1"));
        assert!(wildcard_match("http://*/login", "http://127.0.0.1:8000/login"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("/a*c*e", "/abcde"));
        assert!(!wildcard_match("/users/*", "/posts/1"));
        assert!(!wildcard_match("/users", "/users/1"));
    }

    #[test]
    fn json_compares_loosely() {
        assert!(loosely_equal(&json!(1), &json!(1.0)));
        assert!(loosely_equal(&json!("2"), &json!(2)));
        assert!(loosely_equal(&json!({"a": [1]}), &json!({"a": [1.0]})));
        assert!(!loosely_equal(&json!(true), &json!(false)));
    }

    #[test]
    fn query_strings_group_arrays() {
        let url = url::Url::parse("http://x.test/?tags[]=a&tags[]=b&page=2&page=3").unwrap();
        assert_eq!(
            query_parameters(&url),
            vec![
                ("tags".into(), vec!["a".into(), "b".into()]),
                ("page".into(), vec!["3".into()])
            ]
        );
    }
}
