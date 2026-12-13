//! How Dusk turns selectors into elements, after `Laravel\Dusk\ElementResolver`.

use crate::webdriver::{Element, Locator, Result, Session, WebDriverError};

/// Turns selectors into elements, inside a prefix such as `body` or a `within` block's selector.
///
/// A selector that starts with `@`, such as `@login-button`, finds the element whose `dusk`
/// attribute has that value, unless a page or component names it as a shortcut. A selector that is
/// one ID, such as `#email`, finds that element anywhere on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolver {
    /// The selector every other selector is inside.
    pub prefix: String,
    /// The shortcuts of the current page and component, such as `@email` for `input[name=email]`.
    pub elements: Vec<(String, String)>,
    /// The attribute `@name` selectors match, `dusk` by default.
    pub attribute: String,
}

impl Default for Resolver {
    fn default() -> Self {
        Self::new("body")
    }
}

impl Resolver {
    /// A resolver inside `prefix`.
    #[must_use]
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into().trim().to_owned(),
            elements: Vec::new(),
            attribute: "dusk".to_owned(),
        }
    }

    /// The full CSS selector for `selector`: shortcuts replaced, `@name` turned into an attribute
    /// selector, and the prefix in front.
    #[must_use]
    pub fn format(&self, selector: &str) -> String {
        let mut sorted: Vec<&(String, String)> = self.elements.iter().collect();
        sorted.sort_by_key(|(key, _)| std::cmp::Reverse(key.len()));
        let mut formatted = selector.to_owned();
        for (key, value) in sorted {
            if !key.is_empty() {
                formatted = formatted.replace(key.as_str(), value);
            }
        }
        if formatted.starts_with('@') && formatted == selector {
            formatted = self.dusk_attributes(&formatted);
        }

        format!("{} {formatted}", self.prefix).trim().to_owned()
    }

    /// `@name` replaced with `[dusk="name"]` everywhere in `selector`.
    fn dusk_attributes(&self, selector: &str) -> String {
        let mut out = String::new();
        let mut rest = selector;
        while let Some(at) = rest.find('@') {
            out.push_str(&rest[..at]);
            let name_len = rest[at + 1..]
                .find(|c: char| c.is_whitespace() || c == ')')
                .unwrap_or(rest.len() - at - 1);
            if name_len == 0 {
                out.push('@');
            } else {
                out.push_str(&format!(
                    "[{}=\"{}\"]",
                    self.attribute,
                    &rest[at + 1..at + 1 + name_len]
                ));
            }
            rest = &rest[at + 1 + name_len..];
        }
        out.push_str(rest);
        out
    }

    /// The ID in `selector` when it's one ID, such as `email` in `#email`.
    fn id_of(selector: &str) -> Option<&str> {
        let id = selector.strip_prefix('#')?;
        (!id.is_empty()
            && id
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == ':'))
        .then_some(id)
    }

    async fn find_by_id(&self, session: &Session, selector: &str) -> Result<Option<Element>> {
        match Self::id_of(selector) {
            Some(id) => {
                let escaped = id.replace('\\', "\\\\").replace('"', "\\\"");
                session
                    .find(Locator::Css, &format!("[id=\"{escaped}\"]"))
                    .await
                    .map(Some)
            }
            None => Ok(None),
        }
    }

    /// The element `selector` finds.
    ///
    /// # Errors
    ///
    /// Fails with `no such element` when none matches.
    pub async fn find_or_fail(&self, session: &Session, selector: &str) -> Result<Element> {
        if let Some(element) = self.find_by_id(session, selector).await? {
            return Ok(element);
        }
        session.find(Locator::Css, &self.format(selector)).await
    }

    /// The element `selector` finds, or `None`.
    pub async fn find(&self, session: &Session, selector: &str) -> Option<Element> {
        self.find_or_fail(session, selector).await.ok()
    }

    /// The element the first of `selectors` that matches finds.
    ///
    /// # Errors
    ///
    /// Fails with the last selector's error when none matches.
    pub async fn first_or_fail(&self, session: &Session, selectors: &[String]) -> Result<Element> {
        let mut last = WebDriverError::new("no such element", "no selectors were given");
        for selector in selectors {
            match self.find_or_fail(session, selector).await {
                Ok(element) => return Ok(element),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    /// Every element `selector` finds.
    pub async fn all(&self, session: &Session, selector: &str) -> Vec<Element> {
        session
            .find_all(Locator::Css, &self.format(selector))
            .await
            .unwrap_or_default()
    }

    /// The field to type into: by ID, then `input` or `textarea` by name, then by selector.
    ///
    /// # Errors
    ///
    /// Fails when nothing matches.
    pub async fn resolve_for_typing(&self, session: &Session, field: &str) -> Result<Element> {
        if let Some(element) = self.find_by_id(session, field).await? {
            return Ok(element);
        }
        self.first_or_fail(
            session,
            &[
                format!("input[name='{field}']"),
                format!("textarea[name='{field}']"),
                field.to_owned(),
            ],
        )
        .await
    }

    /// The `select` to choose from: by ID, then by name, then by selector.
    ///
    /// # Errors
    ///
    /// Fails when nothing matches.
    pub async fn resolve_for_selection(&self, session: &Session, field: &str) -> Result<Element> {
        if let Some(element) = self.find_by_id(session, field).await? {
            return Ok(element);
        }
        self.first_or_fail(session, &[format!("select[name='{field}']"), field.to_owned()])
            .await
    }

    /// The options of the `select` `field` whose values are among `values`.
    ///
    /// # Errors
    ///
    /// Fails when the field can't be found.
    pub async fn resolve_select_options(
        &self,
        session: &Session,
        field: &str,
        values: &[String],
    ) -> Result<Vec<Element>> {
        let options = self
            .resolve_for_selection(session, field)
            .await?
            .find_all(Locator::TagName, "option")
            .await?;
        let mut matching = Vec::new();
        for option in options {
            if let Some(value) = option.attribute("value").await?
                && values.contains(&value)
            {
                matching.push(option);
            }
        }
        Ok(matching)
    }

    /// The radio button for `value` in the group `field`.
    ///
    /// # Errors
    ///
    /// Fails when nothing matches, or when no value was given for a group.
    pub async fn resolve_for_radio_selection(
        &self,
        session: &Session,
        field: &str,
        value: Option<&str>,
    ) -> Result<Element> {
        if let Some(element) = self.find_by_id(session, field).await? {
            return Ok(element);
        }
        let Some(value) = value else {
            return Err(WebDriverError::new(
                "invalid argument",
                format!("No value was provided for radio button [{field}]."),
            ));
        };
        self.first_or_fail(
            session,
            &[
                format!("input[type=radio][name='{field}'][value='{value}']"),
                field.to_owned(),
            ],
        )
        .await
    }

    /// The checkbox `field`, with `value` when given.
    ///
    /// # Errors
    ///
    /// Fails when nothing matches.
    pub async fn resolve_for_checking(
        &self,
        session: &Session,
        field: Option<&str>,
        value: Option<&str>,
    ) -> Result<Element> {
        if let Some(field) = field
            && let Some(element) = self.find_by_id(session, field).await?
        {
            return Ok(element);
        }
        let mut selector = "input[type=checkbox]".to_owned();
        if let Some(field) = field {
            selector.push_str(&format!("[name='{field}']"));
        }
        if let Some(value) = value {
            selector.push_str(&format!("[value='{value}']"));
        }
        let mut selectors = vec![selector];
        if let Some(field) = field {
            selectors.push(field.to_owned());
        }
        self.first_or_fail(session, &selectors).await
    }

    /// The file input `field`.
    ///
    /// # Errors
    ///
    /// Fails when nothing matches.
    pub async fn resolve_for_attachment(&self, session: &Session, field: &str) -> Result<Element> {
        if let Some(element) = self.find_by_id(session, field).await? {
            return Ok(element);
        }
        self.first_or_fail(
            session,
            &[format!("input[type=file][name='{field}']"), field.to_owned()],
        )
        .await
    }

    /// Any form field named `field`: `input`, `textarea`, `select`, or `button`.
    ///
    /// # Errors
    ///
    /// Fails when nothing matches.
    pub async fn resolve_for_field(&self, session: &Session, field: &str) -> Result<Element> {
        if let Some(element) = self.find_by_id(session, field).await? {
            return Ok(element);
        }
        self.first_or_fail(
            session,
            &[
                format!("input[name='{field}']"),
                format!("textarea[name='{field}']"),
                format!("select[name='{field}']"),
                format!("button[name='{field}']"),
                field.to_owned(),
            ],
        )
        .await
    }

    /// The button `button` names: by ID, selector, name, value, then text.
    ///
    /// # Errors
    ///
    /// Fails when no button matches.
    pub async fn resolve_for_button_press(&self, session: &Session, button: &str) -> Result<Element> {
        if let Ok(Some(element)) = self.find_by_id(session, button).await {
            return Ok(element);
        }
        if let Some(element) = self.find(session, button).await {
            return Ok(element);
        }
        for selector in [
            format!("input[type=submit][name='{button}']"),
            format!("input[type=button][value='{button}']"),
            format!("button[name='{button}']"),
        ] {
            if let Some(element) = self.find(session, &selector).await {
                return Ok(element);
            }
        }
        for element in self.all(session, "input[type=submit]").await {
            if element.attribute("value").await.ok().flatten().as_deref() == Some(button) {
                return Ok(element);
            }
        }
        let buttons = self.all(session, "button").await;
        let mut texts = Vec::with_capacity(buttons.len());
        for element in &buttons {
            let text = element.text().await.unwrap_or_default();
            if text.trim() == button {
                return Ok(element.clone());
            }
            texts.push(text);
        }
        for (element, text) in buttons.iter().zip(texts) {
            if text.contains(button) {
                return Ok(element.clone());
            }
        }

        Err(WebDriverError::new(
            "no such element",
            format!("Unable to locate button [{button}]."),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(elements: &[(&str, &str)]) -> Resolver {
        Resolver {
            elements: elements.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(),
            ..Resolver::default()
        }
    }

    #[test]
    fn selectors_go_inside_the_prefix() {
        assert_eq!(Resolver::default().format("#email"), "body #email");
        assert_eq!(Resolver::new("  .card ").format("a"), ".card a");
        assert_eq!(Resolver::default().format(""), "body");
    }

    #[test]
    fn dusk_selectors_become_attribute_selectors() {
        assert_eq!(Resolver::default().format("@login"), "body [dusk=\"login\"]");
        assert_eq!(
            Resolver::default().format("@list @item > span"),
            "body [dusk=\"list\"] [dusk=\"item\"] > span"
        );
        let resolver = Resolver {
            attribute: "data-dusk".into(),
            ..Resolver::default()
        };
        assert_eq!(resolver.format("@login"), "body [data-dusk=\"login\"]");
    }

    #[test]
    fn shortcuts_replace_the_longest_first() {
        let resolver = with(&[("@email", "input[name=email]"), ("@email-confirm", "#confirm")]);
        assert_eq!(resolver.format("@email-confirm"), "body #confirm");
        assert_eq!(resolver.format("@email"), "body input[name=email]");
        // A selector a shortcut changed isn't treated as a dusk selector...
        assert_eq!(with(&[("@a", "@b")]).format("@a"), "body @b");
    }

    #[test]
    fn single_ids_are_found_anywhere() {
        assert_eq!(Resolver::id_of("#email"), Some("email"));
        assert_eq!(Resolver::id_of("#user:name-1"), Some("user:name-1"));
        assert_eq!(Resolver::id_of("#a .b"), None);
        assert_eq!(Resolver::id_of("email"), None);
        assert_eq!(Resolver::id_of("#"), None);
    }
}
