//! `dusk:chrome-driver`'s downloads, against a fake Chrome for Testing server.

use std::sync::{Arc, Mutex};

use dusk::console::chrome_driver::Downloader;
use laravel::axum::Router;
use laravel::axum::extract::Request;
use laravel::axum::http::StatusCode;
use laravel::axum::response::{IntoResponse, Response};
use serde_json::json;

/// A zip holding `files`, stored without compression.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, contents) in files {
        let offset = out.len() as u32;
        let fields = |central: bool| {
            let mut h = Vec::new();
            if central {
                h.extend(20u16.to_le_bytes());
            }
            h.extend(10u16.to_le_bytes());
            h.extend(0u16.to_le_bytes());
            h.extend(0u16.to_le_bytes());
            h.extend([0; 8]);
            h.extend((contents.len() as u32).to_le_bytes());
            h.extend((contents.len() as u32).to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            if central {
                h.extend([0; 10]);
                h.extend(offset.to_le_bytes());
            }
            h.extend(name.as_bytes());
            h
        };
        out.extend(b"PK\x03\x04");
        out.extend(fields(false));
        out.extend(*contents);
        central.extend(b"PK\x01\x02");
        central.extend(fields(true));
    }
    let start = out.len() as u32;
    out.extend(&central);
    out.extend(b"PK\x05\x06");
    out.extend([0; 4]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0; 2]);
    out
}

/// A server that answers like Chrome for Testing and the legacy storage, recording each path.
async fn server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let handler = {
        let (base, seen) = (base.clone(), Arc::clone(&seen));
        move |request: Request| {
            let (base, seen) = (base.clone(), Arc::clone(&seen));
            async move {
                let path = request.uri().path().to_owned();
                seen.lock().unwrap().push(path.clone());
                let download =
                    |platform: &str| json!({ "platform": platform, "url": format!("{base}/download/{platform}.zip") });
                let response: Response = match path.as_str() {
                    "/cft/last-known-good-versions-with-downloads.json" => {
                        json!({ "channels": { "Stable": { "version": "158.0.8127.108" } } }).to_string().into_response()
                    }
                    "/cft/latest-versions-per-milestone-with-downloads.json" => json!({ "milestones": {
                        "158": { "version": "158.0.8127.108", "downloads": { "chromedriver": [download("linux64"), download("mac-arm64"), download("win32")] } },
                        "120": { "version": "120.0.6099.109", "downloads": { "chromedriver": [download("linux64")] } },
                    } })
                    .to_string()
                    .into_response(),
                    "/legacy/LATEST_RELEASE_100" => "100.0.4896.60\n".into_response(),
                    "/download/linux64.zip" => zip(&[("chromedriver-linux64/LICENSE.chromedriver", b"license"), ("chromedriver-linux64/chromedriver", b"linux binary")]).into_response(),
                    "/download/mac-arm64.zip" => zip(&[("chromedriver-mac-arm64/chromedriver", b"mac binary")]).into_response(),
                    "/legacy/100.0.4896.60/chromedriver_mac64.zip" => zip(&[("chromedriver", b"legacy binary")]).into_response(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                };
                response
            }
        }
    };
    tokio::spawn(async move {
        laravel::axum::serve(listener, Router::new().fallback(handler))
            .await
            .unwrap();
    });
    (base, seen)
}

async fn downloader() -> (Downloader, Arc<Mutex<Vec<String>>>) {
    let (base, seen) = server().await;
    let mut downloader = Downloader::new(None, false).unwrap();
    downloader.chrome_for_testing = format!("{base}/cft");
    downloader.legacy = format!("{base}/legacy");
    (downloader, seen)
}

#[tokio::test]
async fn versions_resolve_as_dusk_resolves_them() {
    let (downloader, _) = downloader().await;
    assert_eq!(downloader.version(None).await.unwrap(), "158.0.8127.108");
    assert_eq!(downloader.version(Some("158")).await.unwrap(), "158.0.8127.108");
    assert_eq!(downloader.version(Some("100")).await.unwrap(), "100.0.4896.60");
    assert_eq!(downloader.version(Some("69")).await.unwrap(), "2.44");
    assert_eq!(downloader.version(Some("43")).await.unwrap(), "2.20");
    assert_eq!(
        downloader.version(Some("120.0.6099.109")).await.unwrap(),
        "120.0.6099.109"
    );
    assert!(downloader.version(Some("999")).await.is_err());
    assert!(downloader.version(Some("30")).await.is_err());
}

#[tokio::test]
async fn download_urls_follow_the_platform_and_era() {
    let (downloader, _) = downloader().await;
    assert!(
        downloader
            .download_url("158.0.8127.108", "mac-arm")
            .await
            .unwrap()
            .ends_with("/download/mac-arm64.zip")
    );
    assert!(
        downloader
            .download_url("158.0.8127.108", "linux")
            .await
            .unwrap()
            .ends_with("/download/linux64.zip")
    );
    assert!(downloader.download_url("158.0.8127.108", "linux-arm").await.is_err());
    assert!(
        downloader
            .download_url("100.0.4896.60", "mac-intel")
            .await
            .unwrap()
            .ends_with("/legacy/100.0.4896.60/chromedriver_mac64.zip")
    );
    assert!(
        downloader
            .download_url("2.44", "linux")
            .await
            .unwrap()
            .ends_with("/legacy/2.44/chromedriver_linux64.zip")
    );
}

#[tokio::test]
async fn binaries_install_under_dusk_names() {
    let (downloader, seen) = downloader().await;
    let dir = tempfile::tempdir().unwrap();

    let linux = downloader.install("158.0.8127.108", "linux", dir.path()).await.unwrap();
    assert_eq!(linux, dir.path().join("chromedriver-linux"));
    assert_eq!(std::fs::read(&linux).unwrap(), b"linux binary");

    let mac = downloader
        .install("100.0.4896.60", "mac-intel", dir.path())
        .await
        .unwrap();
    assert_eq!(std::fs::read(mac).unwrap(), b"legacy binary");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&linux).unwrap().permissions().mode() & 0o777, 0o755);
    }
    assert!(seen.lock().unwrap().contains(&"/download/linux64.zip".to_owned()));

    let error = downloader
        .install("120.0.6099.109", "win", dir.path())
        .await
        .unwrap_err();
    assert_eq!(error, "Could not get the ChromeDriver version.");
}

/// Downloads the real ChromeDriver for the installed Chrome, as `dusk:chrome-driver --detect`
/// does, or the latest without Chrome. Run it with `cargo test -- --ignored`, setting
/// `DUSK_INSTALL_DIR` to keep the binary.
#[tokio::test]
#[ignore = "downloads from the network"]
async fn the_chromedriver_for_the_installed_chrome_downloads() {
    let downloader = Downloader::new(None, false).unwrap();
    let detected = dusk::console::chrome_driver::detect_chrome_version(dusk::os::id()).await;
    let version = downloader.version(detected.as_deref()).await.unwrap();
    let temp = tempfile::tempdir().unwrap();
    let dir = std::env::var("DUSK_INSTALL_DIR").map_or_else(|_| temp.path().to_path_buf(), Into::into);
    let path = downloader.install(&version, dusk::os::id(), &dir).await.unwrap();
    assert!(std::fs::metadata(path).unwrap().len() > 1_000_000);
}
