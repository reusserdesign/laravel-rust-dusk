//! Navigating, the window, screenshots, logs, and scoping, after `Laravel\Dusk\Browser`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;

use crate::browser::{Browser, RESPONSIVE_SCREEN_SIZES, Steps, forward, page_elements};
use crate::page::{Component, Page};
use crate::resolver::Resolver;
use crate::webdriver::Locator;

impl Steps {
    /// Visit `url`. A path, such as `/login`, goes to the application under test, and so does one
    /// of the application's own links, such as `laravel::url::route`'s, which start with
    /// `APP_URL`.
    pub fn visit(self, url: impl Into<String>) -> Self {
        let url = url.into();
        self.step(move |b| async move {
            let address = b.shared().links.address(&url);
            Ok(b.session().navigate(&address).await?)
        })
    }

    /// Visit a link from `laravel::url::route`. Dusk's `visitRoute` takes a route's name; Laravel
    /// for Rust finds routes by their handlers, so build the link first.
    pub fn visit_route(self, url: impl Into<String>) -> Self {
        self.visit(url)
    }

    /// Visit `page`'s URL, then check that the browser is on it and use its shortcuts.
    pub fn visit_page(self, page: impl Page) -> Self {
        let page: Arc<dyn Page> = Arc::new(page);
        let url = page.url();
        self.visit(url).on_arc(page)
    }

    /// Go to a blank page.
    pub fn blank(self) -> Self {
        self.step(|b| async move { Ok(b.session().navigate("about:blank").await?) })
    }

    /// Say the browser is on `page`: check it with the page's `assert`, then use its shortcuts.
    pub fn on(self, page: impl Page) -> Self {
        self.on_arc(Arc::new(page))
    }

    fn on_arc(self, page: Arc<dyn Page>) -> Self {
        self.step(move |b| async move {
            set_page(&b, Arc::clone(&page));
            page.assert(Steps::new(b)).try_run().await
        })
    }

    /// Use `page`'s shortcuts without checking that the browser is on it.
    pub fn on_without_assert(self, page: impl Page) -> Self {
        let page: Arc<dyn Page> = Arc::new(page);
        self.step(move |b| async move {
            set_page(&b, page);
            Ok(())
        })
    }

    /// Reload the page.
    pub fn refresh(self) -> Self {
        self.step(|b| async move { Ok(b.session().refresh().await?) })
    }

    /// Go back in history.
    pub fn back(self) -> Self {
        self.step(|b| async move { Ok(b.session().back().await?) })
    }

    /// Go forward in history.
    pub fn forward(self) -> Self {
        self.step(|b| async move { Ok(b.session().forward().await?) })
    }

    /// Maximize the window.
    pub fn maximize(self) -> Self {
        self.step(|b| async move { Ok(b.session().maximize().await?) })
    }

    /// Resize the window.
    pub fn resize(self, width: i64, height: i64) -> Self {
        self.step(move |b| async move {
            Ok(b.session()
                .set_window_rect(None, None, Some(width), Some(height))
                .await?)
        })
    }

    /// Resize the window to fit the page's content.
    pub fn fit_content(self) -> Self {
        self.step(|b| async move { b.fit_content_now().await })
    }

    /// Don't fit the window to the content before a failure screenshot.
    pub fn disable_fit_on_failure(self) -> Self {
        self.step(|b| async move {
            b.inner.fit_on_failure.store(false, Ordering::SeqCst);
            Ok(())
        })
    }

    /// Fit the window to the content before a failure screenshot, as browsers do by default.
    pub fn enable_fit_on_failure(self) -> Self {
        self.step(|b| async move {
            b.inner.fit_on_failure.store(true, Ordering::SeqCst);
            Ok(())
        })
    }

    /// Move the window. Dusk calls it `move`, a Rust keyword.
    pub fn move_to(self, x: i64, y: i64) -> Self {
        self.step(move |b| async move { Ok(b.session().set_window_rect(Some(x), Some(y), None, None).await?) })
    }

    /// Scroll the element into view.
    pub fn scroll_into_view(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            b.session()
                .execute(
                    "document.querySelector(arguments[0]).scrollIntoView();",
                    vec![json!(b.format(&selector))],
                )
                .await?;
            Ok(())
        })
    }

    /// Scroll the page so the element is at the top.
    pub fn scroll_to(self, selector: impl Into<String>) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            b.session()
                .execute(
                    "var el = document.querySelector(arguments[0]); \
                     window.scrollTo(window.pageXOffset, el.getBoundingClientRect().top + window.pageYOffset);",
                    vec![json!(b.format(&selector))],
                )
                .await?;
            Ok(())
        })
    }

    /// Save a screenshot as `tests/browser/screenshots/{name}.png`.
    pub fn screenshot(self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.step(move |b| async move { b.save_screenshot(&name).await })
    }

    /// Save a screenshot at each of Dusk's responsive sizes, as `{name}-xs.png` and so on, or
    /// `{name}/xs.png` when `name` ends with `/`.
    pub fn responsive_screenshots(self, name: impl Into<String>) -> Self {
        let mut name = name.into();
        if !name.ends_with('/') {
            name.push('-');
        }
        self.step(move |b| async move {
            for (device, width, height) in RESPONSIVE_SCREEN_SIZES {
                b.session()
                    .set_window_rect(None, None, Some(width), Some(height))
                    .await?;
                b.save_screenshot(&format!("{name}{device}")).await?;
            }
            Ok(())
        })
    }

    /// Save a screenshot of one element.
    pub fn screenshot_element(self, selector: impl Into<String>, name: impl Into<String>) -> Self {
        let (selector, name) = (selector.into(), name.into());
        self.scroll_into_view(selector.clone()).step(move |b| async move {
            let element = b.session().find(Locator::Css, &b.format(&selector)).await?;
            let png = element.screenshot().await?;
            let path = b.shared().screenshots.join(format!("{name}.png"));
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(path, png).map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    /// Save the console's log as `tests/browser/console/{name}.log`, when it has any entries.
    pub fn store_console_log(self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.step(move |b| async move { b.save_console_log(&name).await })
    }

    /// Save the page's source as `tests/browser/source/{name}.txt`.
    pub fn store_source(self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.step(move |b| async move { b.save_source(&name).await })
    }

    /// Run `steps` inside the iframe `selector`, then return to the page.
    pub fn within_frame(
        self,
        selector: impl Into<String>,
        steps: impl FnOnce(Steps) -> Steps + Send + 'static,
    ) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let frame = b.resolver().find_or_fail(b.session(), &selector).await?;
            b.session().switch_to_frame(Some(&frame)).await?;
            let result = steps(Steps::new(b.clone())).try_run().await;
            b.session().switch_to_frame(None).await?;
            result
        })
    }

    /// Run `steps` with every selector inside `selector`.
    pub fn within(self, selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let child = b.child(b.format(&selector));
            steps(Steps::new(child)).try_run().await
        })
    }

    /// Dusk's other name for [`within`](Self::within).
    pub fn with(self, selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static) -> Self {
        self.within(selector, steps)
    }

    /// Run `steps` inside `component`: check it with its `assert`, then use its selector and
    /// shortcuts.
    pub fn within_component(
        self,
        component: impl Component,
        steps: impl FnOnce(Steps) -> Steps + Send + 'static,
    ) -> Self {
        let component: Arc<dyn Component> = Arc::new(component);
        self.step(move |b| async move {
            let child = on_component(&b, component).await?;
            steps(Steps::new(child)).try_run().await
        })
    }

    /// Run `steps` with selectors inside `selector` from the top of the page, outside the current
    /// `within`.
    pub fn elsewhere(self, selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static) -> Self {
        let selector = selector.into();
        self.step(move |b| async move {
            let child = b.child(format!("body {selector}"));
            steps(Steps::new(child)).try_run().await
        })
    }

    /// Wait for `selector`, from the top of the page, then run `steps` inside it.
    pub fn elsewhere_when_available(
        self,
        selector: impl Into<String>,
        steps: impl FnOnce(Steps) -> Steps + Send + 'static,
    ) -> Self {
        let selector = selector.into();
        self.elsewhere("", move |b| b.when_available(selector, steps))
    }

    /// Wait `milliseconds`.
    pub fn pause(self, milliseconds: u64) -> Self {
        self.step(move |_| async move {
            tokio::time::sleep(Duration::from_millis(milliseconds)).await;
            Ok(())
        })
    }

    /// Wait `milliseconds` when `condition` holds.
    pub fn pause_if(self, condition: bool, milliseconds: u64) -> Self {
        if condition { self.pause(milliseconds) } else { self }
    }

    /// Wait `milliseconds` unless `condition` holds.
    pub fn pause_unless(self, condition: bool, milliseconds: u64) -> Self {
        self.pause_if(!condition, milliseconds)
    }

    /// Add the steps `steps` adds, such as a page's action.
    pub fn tap(self, steps: impl FnOnce(Steps) -> Steps + Send + 'static) -> Self {
        self.step(move |b| async move { steps(Steps::new(b)).try_run().await })
    }

    /// Run async code of your own between steps, such as reading a value to assert on.
    pub fn then<F, Fut>(self, callback: F) -> Self
    where
        F: FnOnce(Browser) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        self.step(move |b| async move {
            callback(b).await;
            Ok(())
        })
    }

    /// Print the page's source.
    pub fn dump(self) -> Self {
        self.step(|b| async move {
            println!("{}", b.session().source().await?);
            Ok(())
        })
    }

    /// Wait up to `seconds` in this browser's waits from now on, instead of 5, as Dusk's
    /// `Browser::$waitSeconds` sets.
    pub fn wait_seconds(self, seconds: u64) -> Self {
        self.step(move |b| async move {
            b.shared().wait_seconds.store(seconds, Ordering::SeqCst);
            Ok(())
        })
    }
}

fn set_page(browser: &Browser, page: Arc<dyn Page>) {
    browser.set_scope(|scope| {
        scope.resolver.elements = page_elements(page.as_ref());
        scope.page = Some(page);
    });
}

/// A browser inside `component`, after Dusk's `component` and `onComponent`.
async fn on_component(browser: &Browser, component: Arc<dyn Component>) -> crate::StepResult<Browser> {
    let parent = browser.resolver();
    let child = browser.child(parent.format(""));
    let mut elements = component.elements();
    for (key, value) in &parent.elements {
        if !elements.iter().any(|(existing, _)| existing == key) {
            elements.push((key.clone(), value.clone()));
        }
    }
    child.set_scope(|scope| {
        scope.resolver.elements = elements;
        scope.component = Some(Arc::clone(&component));
    });
    component.assert(Steps::new(child.clone())).try_run().await?;
    let prefix = child.format(&component.selector());
    child.set_scope(|scope| {
        scope.resolver = Resolver {
            prefix,
            ..scope.resolver.clone()
        }
    });
    Ok(child)
}

impl Browser {
    /// A browser inside `component`, after checking the page has it.
    pub async fn component(&self, component: impl Component) -> Browser {
        let result = on_component(self, Arc::new(component)).await;
        self.or_fail(result).await
    }

    /// Quit the browser.
    pub async fn quit(&self) {
        let _ = self.session().quit().await;
    }
}

forward! {
    visit(url: impl Into<String>);
    visit_route(url: impl Into<String>);
    visit_page(page: impl Page);
    blank();
    on(page: impl Page);
    on_without_assert(page: impl Page);
    refresh();
    back();
    forward();
    maximize();
    resize(width: i64, height: i64);
    fit_content();
    disable_fit_on_failure();
    enable_fit_on_failure();
    move_to(x: i64, y: i64);
    scroll_into_view(selector: impl Into<String>);
    scroll_to(selector: impl Into<String>);
    screenshot(name: impl Into<String>);
    responsive_screenshots(name: impl Into<String>);
    screenshot_element(selector: impl Into<String>, name: impl Into<String>);
    store_console_log(name: impl Into<String>);
    store_source(name: impl Into<String>);
    within_frame(selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    within(selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    with(selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    within_component(component: impl Component, steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    elsewhere(selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    elsewhere_when_available(selector: impl Into<String>, steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    pause(milliseconds: u64);
    pause_if(condition: bool, milliseconds: u64);
    pause_unless(condition: bool, milliseconds: u64);
    tap(steps: impl FnOnce(Steps) -> Steps + Send + 'static);
    dump();
    wait_seconds(seconds: u64);
}
