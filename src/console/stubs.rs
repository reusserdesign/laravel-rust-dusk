//! The files `dusk:install`, `dusk:make`, `dusk:page`, and `dusk:component` write.

use std::path::Path;

/// `tests/browser/main.rs`: the browser test target, with an example test.
pub const MAIN: &str = r#"//! Browser tests. Run them with `cargo run -- dusk`, or `cargo test --test browser`.

mod components;
mod pages;

use laravel::testing::prelude::*;

#[laravel::test]
async fn a_basic_browser_test(app: Application) {
    let Some(dusk) = dusk::Dusk::serve(&app).await else { return };

    dusk.browse(|browser| async move {
        browser.visit("/").assert_see("Laravel").await;
    })
    .await;
}
"#;

/// `tests/browser/pages/mod.rs`.
pub const PAGES: &str = "pub mod home_page;\n\n#[allow(unused_imports)]\npub use home_page::HomePage;\n";

/// `tests/browser/components/mod.rs`.
pub const COMPONENTS: &str = "";

/// A page, for `HomePage.stub` and `dusk:page`.
#[must_use]
pub fn page(name: &str) -> String {
    format!(
        r##"use dusk::{{Page, Steps}};

pub struct {name};

impl Page for {name} {{
    /// The URL for the page.
    fn url(&self) -> String {{
        "/".into()
    }}

    /// Assert that the browser is on the page.
    fn assert(&self, browser: Steps) -> Steps {{
        browser.assert_path_is(self.url())
    }}

    /// The element shortcuts for the page.
    fn elements(&self) -> Vec<(String, String)> {{
        vec![("@element".into(), "#selector".into())]
    }}
}}
"##
    )
}

/// A component, for `dusk:component`.
#[must_use]
pub fn component(name: &str) -> String {
    format!(
        r##"use dusk::{{Component, Steps}};

pub struct {name};

impl Component for {name} {{
    /// The root selector for the component.
    fn selector(&self) -> String {{
        "#selector".into()
    }}

    /// Assert that the browser page contains the component.
    fn assert(&self, browser: Steps) -> Steps {{
        browser.assert_visible(self.selector())
    }}

    /// The element shortcuts for the component.
    fn elements(&self) -> Vec<(String, String)> {{
        vec![("@element".into(), "#selector".into())]
    }}
}}
"##
    )
}

/// A test, for `dusk:make`.
#[must_use]
pub fn test(function: &str) -> String {
    format!(
        r##"use laravel::testing::prelude::*;

#[laravel::test]
async fn {function}(app: Application) {{
    let Some(dusk) = dusk::Dusk::serve(&app).await else {{ return }};

    dusk.browse(|browser| async move {{
        browser.visit("/").assert_see("Laravel").await;
    }})
    .await;
}}
"##
    )
}

/// `name`'s Rust type name and module name, such as `LoginPage` and `login_page` for `LoginPage`
/// or `login_page`.
///
/// # Errors
///
/// Fails for a name that isn't a Rust identifier, such as one with a path.
pub fn names(name: &str) -> Result<(String, String), String> {
    let name = name.trim().trim_end_matches(".rs");
    if name.is_empty()
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || name.starts_with(|c: char| c.is_ascii_digit())
    {
        return Err(format!(
            "The name [{name}] needs to be a Rust identifier, such as LoginPage. Nested directories aren't supported."
        ));
    }
    let mut module = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 && !module.ends_with('_') {
                module.push('_');
            }
            module.push(c.to_ascii_lowercase());
        } else {
            module.push(c);
        }
    }
    let type_name = module
        .split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect();
    Ok((type_name, module))
}

/// Write `contents` to `path` unless a file is there.
///
/// # Errors
///
/// Fails when a file exists or can't be written.
pub fn create(path: &Path, contents: &str) -> Result<(), String> {
    if path.exists() {
        return Err(format!("[{}] already exists.", path.display()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(path, contents).map_err(|error| error.to_string())
}

/// Add `line` to the file at `path`, creating it, unless the file has it.
///
/// # Errors
///
/// Fails when the file can't be read or written.
pub fn add_line(path: &Path, line: &str) -> Result<(), String> {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    if existing.lines().any(|existing| existing.trim() == line.trim()) {
        return Ok(());
    }
    let mut contents = existing;
    if !contents.is_empty() && !contents.ends_with('\n') {
        contents.push('\n');
    }
    contents.push_str(line);
    contents.push('\n');
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(path, contents).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_types_and_modules() {
        assert_eq!(names("LoginPage").unwrap(), ("LoginPage".into(), "login_page".into()));
        assert_eq!(names("login_page").unwrap(), ("LoginPage".into(), "login_page".into()));
        assert_eq!(
            names("DatePicker.rs").unwrap(),
            ("DatePicker".into(), "date_picker".into())
        );
        assert!(names("Admin/Users").is_err());
        assert!(names("9lives").is_err());
    }

    #[test]
    fn lines_are_added_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.rs");
        add_line(&path, "pub mod a;").unwrap();
        add_line(&path, "pub mod a;").unwrap();
        add_line(&path, "pub mod b;").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "pub mod a;\npub mod b;\n");
        assert!(create(&path, "x").is_err());
    }
}
