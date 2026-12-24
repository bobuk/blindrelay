//! What the server gives over plain HTTP besides its WebSockets: the pages of the products.
//! Every product has its own host name, so a browser keeps their keys apart.

use std::collections::HashMap;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::HOST;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

/// Any host name.
const ANY: &str = "*";

/// Where a folder is served: `notes.example/app=/srv/notes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub host: String,
    /// `/`, or a path with no `/` at its end.
    pub path: String,
    pub folder: PathBuf,
}

impl FromStr for Mount {
    type Err = String;

    fn from_str(text: &str) -> Result<Mount, String> {
        let (at, folder) = text
            .split_once('=')
            .ok_or("write it as <host>[/<path>]=<folder>")?;
        let (host, path) = at.split_once('/').unwrap_or((at, ""));
        if host.is_empty() || folder.is_empty() {
            return Err("the host and the folder must not be empty".into());
        }
        if path.contains(['{', '}']) {
            return Err("the path must not have { or }".into());
        }
        Ok(Mount {
            host: host.to_ascii_lowercase(),
            path: format!("/{}", path.trim_matches('/')),
            folder: folder.into(),
        })
    }
}

/// Adds the folders to the relay's routes. The relay's own paths win on every host.
pub fn add(relay: Router, sites: &[Mount], apps: &[Mount]) -> Router {
    let mut hosts: HashMap<String, Router> = HashMap::new();
    for (mounts, single_page) in [(sites, false), (apps, true)] {
        for m in mounts {
            let router = hosts.remove(&m.host).unwrap_or_default();
            hosts.insert(m.host.clone(), mount(router, m, single_page));
        }
    }
    let hosts = Arc::new(hosts);
    relay.fallback(move |req: Request| {
        let router = hosts.get(&host(&req)).or_else(|| hosts.get(ANY)).cloned();
        async move { answer(router, req).await }
    })
}

async fn answer(router: Option<Router>, req: Request) -> Response {
    match router {
        Some(router) => router.oneshot(req).await.into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn mount(router: Router, m: &Mount, single_page: bool) -> Router {
    let files = ServeDir::new(&m.folder);
    let index = ServeFile::new(m.folder.join("index.html"));
    let whole = m.path == "/";
    let inner = match (single_page, whole) {
        (true, true) => return router.fallback_service(files.fallback(index)),
        (false, true) => return router.fallback_service(files),
        (true, false) => Router::new().fallback_service(files.fallback(index)),
        (false, false) => Router::new().fallback_service(files),
    };
    let with_slash = format!("{}/", m.path);
    let to = with_slash.clone();
    router
        .route(
            &m.path,
            get(move || async move { Redirect::permanent(&to) }),
        )
        .nest_service(&with_slash, inner)
}

/// The host name the request asks for, in lower case and with no port.
fn host(req: &Request) -> String {
    let header = req.headers().get(HOST).and_then(|h| h.to_str().ok());
    let given = req.uri().host().or(header).unwrap_or_default();
    let name = match given.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => given,
    };
    name.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};

    async fn get_at(app: &Router, host: &str, path: &str) -> (StatusCode, String) {
        let req = Request::get(path).header(HOST, host);
        let r = app.clone().oneshot(req.body(Body::empty()).unwrap()).await;
        let r = r.unwrap();
        let status = r.status();
        let body = to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn at(place: &str, folder: &std::path::Path) -> Mount {
        format!("{place}={}", folder.display()).parse().unwrap()
    }

    #[tokio::test]
    async fn every_host_has_its_own_pages() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["site", "notes", "other"] {
            let folder = dir.path().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("index.html"), name).unwrap();
            std::fs::write(folder.join("sw.js"), format!("{name} sw")).unwrap();
        }
        let app = add(
            Router::new().route("/health", get(|| async { "ok" })),
            &[at("notes.example", &dir.path().join("site"))],
            &[
                at("Notes.example/app/", &dir.path().join("notes")),
                at("other.example", &dir.path().join("other")),
            ],
        );
        let ok = |body: &str| (StatusCode::OK, body.to_string());
        assert_eq!(get_at(&app, "notes.example", "/").await, ok("site"));
        assert_eq!(
            get_at(&app, "notes.example:443", "/app/").await,
            ok("notes")
        );
        assert_eq!(
            get_at(&app, "NOTES.example", "/app/sw.js").await,
            ok("notes sw")
        );
        // A single-page app answers every path; a site does not.
        assert_eq!(get_at(&app, "notes.example", "/app/a/b").await, ok("notes"));
        let missing = get_at(&app, "notes.example", "/nope.html").await;
        assert_eq!(missing.0, StatusCode::NOT_FOUND);
        let moved = get_at(&app, "notes.example", "/app").await;
        assert_eq!(moved.0, StatusCode::PERMANENT_REDIRECT);
        assert_eq!(get_at(&app, "other.example", "/x").await, ok("other"));
        // An unknown host gets no pages, and the relay's own paths work on every host.
        assert_eq!(
            get_at(&app, "else.example", "/").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(get_at(&app, "else.example", "/health").await, ok("ok"));
    }

    #[test]
    fn a_wrong_mount_says_why() {
        for wrong in ["notes.example", "=/srv", "notes.example=", "a/{b}=/srv"] {
            assert!(wrong.parse::<Mount>().is_err(), "{wrong}");
        }
        let any: Mount = "*=/srv/x".parse().unwrap();
        assert_eq!((any.host.as_str(), any.path.as_str()), ("*", "/"));
    }
}
