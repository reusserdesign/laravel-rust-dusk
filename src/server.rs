//! Serving the test's own application on a port, so the browser and the test share one
//! application: its database transaction, clock, and fakes.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use laravel::Application;
use laravel::axum::Router;
use laravel::axum::extract::Request;
use laravel::axum::http::{HeaderValue, StatusCode, Uri, header};
use laravel::axum::response::{IntoResponse, Response};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tower::ServiceExt;

/// Maps between the application's own links, which start with `APP_URL`, and where the browser
/// reaches the application.
#[derive(Debug)]
pub(crate) struct Links {
    /// Where the browser reaches the application, such as `http://127.0.0.1:53124`.
    pub(crate) url: String,
    /// `APP_URL`, without its trailing slash, or `None` when the application isn't served here.
    root: Option<String>,
    /// The signatures of signed links made for `root` that the browser opened here.
    signed: Mutex<HashSet<String>>,
}

impl Links {
    pub(crate) fn new(url: impl Into<String>, root: Option<String>) -> Self {
        Self {
            url: url.into().trim_end_matches('/').to_owned(),
            root: root.map(|root| root.trim_end_matches('/').to_owned()),
            signed: Mutex::default(),
        }
    }

    /// What follows `APP_URL` in one of the application's links, or `None` for any other link.
    fn local_path(&self, link: &str) -> Option<String> {
        let root = self.root.as_deref()?;
        let rest = link.strip_prefix(root)?;
        (rest.is_empty() || rest.starts_with(['/', '?', '#'])).then(|| format!("/{}", rest.trim_start_matches('/')))
    }

    /// Where the browser opens `url`: a path goes to the application, and so does one of the
    /// application's links to `APP_URL`. Other URLs open as they are.
    pub(crate) fn address(&self, url: &str) -> String {
        if let Some(path) = self.local_path(url) {
            if let Some(signature) = signature_of(&path) {
                self.signed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(signature.to_owned());
            }
            return format!("{}{path}", self.url);
        }
        if url.starts_with("http://")
            || url.starts_with("https://")
            || url.starts_with("about:")
            || url.starts_with("data:")
        {
            return url.to_owned();
        }
        format!("{}/{}", self.url, url.trim_start_matches('/'))
    }

    /// A `Location` header's URL, moved from `APP_URL` to where the browser reaches the
    /// application.
    fn location(&self, location: &str) -> Option<String> {
        self.local_path(location).map(|path| format!("{}{path}", self.url))
    }

    /// Have a signed link made for `APP_URL` arrive there, since its signature covers the host.
    fn arrive(&self, request: &mut Request) {
        let Some(root) = &self.root else { return };
        let path = request
            .uri()
            .path_and_query()
            .map_or("/", |path| path.as_str())
            .to_owned();
        let signed = signature_of(&path).is_some_and(|signature| {
            self.signed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(signature)
        });
        if signed
            && let Ok(uri) = format!("{root}{path}").parse::<Uri>()
            && let Some(host) = uri
                .authority()
                .and_then(|host| HeaderValue::from_str(host.as_str()).ok())
        {
            request.headers_mut().insert(header::HOST, host);
            *request.uri_mut() = uri;
        }
    }
}

fn signature_of(link: &str) -> Option<&str> {
    let (_, query) = link.split_once('?')?;
    query
        .split('#')
        .next()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("signature="))
}

/// The application, served on `127.0.0.1` on a free port until dropped.
#[derive(Debug)]
pub(crate) struct Server {
    pub(crate) links: Arc<Links>,
    task: JoinHandle<()>,
}

impl Server {
    pub(crate) async fn start(app: &Application) -> Result<Self, String> {
        app.boot()
            .await
            .map_err(|error| format!("the application failed to boot: {error:#}"))?;
        let failed = |error: std::io::Error| format!("the application couldn't be served: {error}");
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(failed)?;
        let url = format!("http://{}", listener.local_addr().map_err(failed)?);
        let links = Arc::new(Links::new(url, Some(app.config().app.url.clone())));

        let router = app.clone().into_router();
        let handler = {
            let links = Arc::clone(&links);
            move |request: Request| handle(router.clone(), Arc::clone(&links), request)
        };
        let service = Router::new()
            .fallback(handler)
            .into_make_service_with_connect_info::<SocketAddr>();
        let task = tokio::spawn(async move {
            let _ = laravel::axum::serve(listener, service).await;
        });

        Ok(Self { links, task })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle(router: Router, links: Arc<Links>, mut request: Request) -> Response {
    links.arrive(&mut request);

    // A browser drops requests when it leaves a page. Dropping their work halfway would break the
    // database transaction the rest of the test uses, so each request runs to the end on its own.
    let mut response = match tokio::spawn(router.oneshot(request)).await {
        Ok(Ok(response)) => response.into_response(),
        Ok(Err(never)) => match never {},
        Err(error) => return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    };

    if let Some(location) = response
        .headers()
        .get(header::LOCATION)
        .and_then(|location| location.to_str().ok())
        .and_then(|location| links.location(location))
        .and_then(|location| HeaderValue::from_str(&location).ok())
    {
        response.headers_mut().insert(header::LOCATION, location);
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links() -> Links {
        Links::new("http://127.0.0.1:5000/", Some("https://app.test/".into()))
    }

    #[test]
    fn paths_and_app_links_open_on_the_server() {
        let links = links();
        assert_eq!(links.address("/login"), "http://127.0.0.1:5000/login");
        assert_eq!(links.address("login"), "http://127.0.0.1:5000/login");
        assert_eq!(links.address("https://app.test"), "http://127.0.0.1:5000/");
        assert_eq!(
            links.address("https://app.test/users/1?tab=a"),
            "http://127.0.0.1:5000/users/1?tab=a"
        );
        assert_eq!(links.address("https://app.testing/x"), "https://app.testing/x");
        assert_eq!(links.address("https://laravel.com/docs"), "https://laravel.com/docs");
        assert_eq!(links.address("about:blank"), "about:blank");
    }

    #[test]
    fn redirects_to_the_app_come_back_to_the_server() {
        let links = links();
        assert_eq!(
            links.location("https://app.test/dashboard").as_deref(),
            Some("http://127.0.0.1:5000/dashboard")
        );
        assert_eq!(links.location("/dashboard"), None);
        assert_eq!(links.location("https://elsewhere.test/"), None);
    }

    #[test]
    fn signed_links_are_remembered() {
        let links = links();
        links.address("https://app.test/unsubscribe/1?expires=1&signature=abc");
        assert!(links.signed.lock().unwrap().contains("abc"));
        assert_eq!(signature_of("/a?b=1&signature=xyz#top"), Some("xyz"));
        assert_eq!(signature_of("/a"), None);
    }
}
