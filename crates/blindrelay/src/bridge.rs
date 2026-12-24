//! Ordinary HTTP pages of the program, opened through the relay (feature `bridge`).
//!
//! A device sends one HTTP request in the body of a call to [`HTTP_PATH`]; [`Bridge`] checks it and
//! hands it to an [`HttpHandler`] in this process. No port is opened, no address from the request
//! is ever fetched, and a redirect goes back to the device as it is. The bytes are in
//! `docs/protocol.md`.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::future::BoxFuture;
use http::header::HeaderName;
use http::uri::PathAndQuery;
use http::{HeaderValue, Method};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;

use crate::HTTP_PATH;
use crate::daemon::Handler;
use crate::devices::DeviceInfo;
use crate::envelope::{ApiEvent, ApiRequest, ApiResponse};

pub use http;

/// One HTTP request, as it goes in the body of a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpRequest {
    pub method: String,
    /// A path of the program with its query: `/notes?page=2`.
    pub path: String,
    /// Names and values in order; a name may repeat. A character is one byte (Latin-1).
    pub headers: Vec<(String, String)>,
    /// Base64 in the JSON.
    #[serde(with = "bytes")]
    pub body: Vec<u8>,
}

/// The answer to an [`HttpRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    #[serde(with = "bytes")]
    pub body: Vec<u8>,
}

mod bytes {
    use super::{Engine, STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD
            .decode(text)
            .map_err(|_| D::Error::custom("not base64"))
    }
}

/// The program's pages.
pub trait HttpHandler: Send + Sync + 'static {
    /// Answers one request of a paired device. `device` comes from the encrypted session, never
    /// from the request: decide by it what the device may do. The URI has only a path and a query.
    fn request(
        &self,
        device: DeviceInfo,
        request: http::Request<Vec<u8>>,
    ) -> BoxFuture<'static, http::Response<Vec<u8>>>;
}

/// A [`Handler`] that answers the calls to [`HTTP_PATH`] with an [`HttpHandler`].
pub struct Bridge {
    pages: Arc<dyn HttpHandler>,
    api: Option<Arc<dyn Handler>>,
    /// Never sends: the stream of a program with no events of its own.
    silent: broadcast::Sender<ApiEvent>,
}

impl Bridge {
    /// Pages only: any other call gets 404, and there are no events.
    pub fn new(pages: Arc<dyn HttpHandler>) -> Bridge {
        Bridge {
            pages,
            api: None,
            silent: broadcast::channel(1).0,
        }
    }

    /// Pages next to the calls and events of `api`.
    pub fn with_api(pages: Arc<dyn HttpHandler>, api: Arc<dyn Handler>) -> Bridge {
        Bridge {
            api: Some(api),
            ..Bridge::new(pages)
        }
    }
}

impl Handler for Bridge {
    fn request(&self, device: DeviceInfo, req: ApiRequest) -> BoxFuture<'static, ApiResponse> {
        if req.path != HTTP_PATH {
            return match &self.api {
                Some(api) => api.request(device, req),
                None => refuse(404, "bridge.no_such_call"),
            };
        }
        if req.method != "POST" {
            return refuse(405, "bridge.call_method");
        }
        let given = req.body.map(serde_json::from_value::<HttpRequest>);
        let Some(Ok(given)) = given else {
            return refuse(400, "bridge.body");
        };
        let request = match given.check() {
            Ok(request) => request,
            Err(rule) => return refuse(400, rule),
        };
        let answer = self.pages.request(device, request);
        Box::pin(async move {
            let (head, body) = answer.await.into_parts();
            let status = head.status.as_u16();
            if !(200..600).contains(&status) {
                return error(502, "bridge.status");
            }
            let headers = head.headers.iter();
            let kept = headers.filter(|(name, _)| !dropped_from_response(name.as_str()));
            let response = HttpResponse {
                status,
                headers: kept.map(|(n, v)| (n.to_string(), text(v))).collect(),
                body,
            };
            ApiResponse {
                status: 200,
                body: serde_json::to_value(response).expect("a response is plain JSON"),
            }
        })
    }

    fn events_since(&self, after: u64) -> Vec<ApiEvent> {
        self.api
            .as_ref()
            .map_or_else(Vec::new, |api| api.events_since(after))
    }

    fn subscribe(&self) -> broadcast::Receiver<ApiEvent> {
        match &self.api {
            Some(api) => api.subscribe(),
            None => self.silent.subscribe(),
        }
    }
}

fn error(status: u16, rule: &str) -> ApiResponse {
    ApiResponse {
        status,
        body: json!({ "rule": rule }),
    }
}

fn refuse(status: u16, rule: &'static str) -> BoxFuture<'static, ApiResponse> {
    Box::pin(async move { error(status, rule) })
}

impl HttpRequest {
    /// The request for the handler, or the rule it breaks.
    fn check(self) -> Result<http::Request<Vec<u8>>, &'static str> {
        let method =
            Method::from_bytes(self.method.as_bytes()).map_err(|_| "bridge.http_method")?;
        if method == Method::CONNECT || method == Method::TRACE {
            return Err("bridge.http_method");
        }
        let target = local_target(&self.path).ok_or("bridge.target")?;
        let mut request = http::Request::new(self.body);
        *request.method_mut() = method;
        *request.uri_mut() = target.into();
        for (name, value) in &self.headers {
            if refused_in_request(name) {
                return Err("bridge.header");
            }
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| "bridge.header")?;
            let value = latin1(value)
                .and_then(|v| HeaderValue::from_bytes(&v).ok())
                .ok_or("bridge.header")?;
            request
                .headers_mut()
                .try_append(name, value)
                .map_err(|_| "bridge.header")?;
        }
        Ok(request)
    }
}

/// A path of the program with its query. An address, an authority (`//host`), a fragment and the
/// library's own paths are not one.
fn local_target(path: &str) -> Option<PathAndQuery> {
    let authority = path.starts_with("//") || path.contains('\\');
    let plain = path.bytes().all(|b| b.is_ascii_graphic() && b != b'#');
    if !path.starts_with('/') || authority || !plain || path.starts_with("/.blindrelay") {
        return None;
    }
    let target: PathAndQuery = path.parse().ok()?;
    // Nothing may be lost on the way: the handler gets exactly this text.
    (target.as_str() == path).then_some(target)
}

/// Headers of one connection. They mean nothing here, in either direction.
const CONNECTION: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Headers by which a request could name another host, client, method or path than its own.
const SPOOFED: &[&str] = &[
    "client-ip",
    "content-length",
    "cookie",
    "expect",
    "forwarded",
    "host",
    "remote-user",
    "true-client-ip",
    "via",
    "x-client-ip",
    "x-cluster-client-ip",
    "x-http-method",
    "x-http-method-override",
    "x-method-override",
    "x-real-ip",
    "x-remote-user",
    "x-rewrite-url",
];

/// The same by the beginning of a name.
const SPOOFED_PREFIXES: &[&str] = &[
    "cf-connecting-",
    "x-blindrelay-",
    "x-device-",
    "x-forwarded-",
    "x-original-",
];

fn refused_in_request(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    CONNECTION.contains(&name.as_str())
        || SPOOFED.contains(&name.as_str())
        || SPOOFED_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// A page has no cookies here: every computer's pages share one origin in the browser.
fn dropped_from_response(name: &str) -> bool {
    CONNECTION.contains(&name) || ["content-length", "set-cookie"].contains(&name)
}

/// The bytes of a header value, one character each.
fn text(value: &HeaderValue) -> String {
    value.as_bytes().iter().map(|&b| char::from(b)).collect()
}

fn latin1(value: &str) -> Option<Vec<u8>> {
    value.chars().map(|c| u8::try_from(c).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_path_of_the_program_is_a_target() {
        for good in ["/", "/a/b?x=1&y=%20", "/a//b", "/?u=http://other.example/"] {
            assert_eq!(local_target(good).unwrap().as_str(), good);
        }
        for bad in [
            "",
            "*",
            "a",
            "?x",
            "//other.example/a",
            "/\\other.example",
            "http://other.example/",
            "other.example:80",
            "/a b",
            "/a#b",
            "/я",
            "/a\r\nhost: x",
            "/.blindrelay/ping",
            "/.blindrelay/http",
        ] {
            assert!(local_target(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn the_json_has_the_documented_shape() {
        let request = HttpRequest {
            method: "POST".into(),
            path: "/a?b=1".into(),
            headers: vec![("x-tag".into(), "ÿ".into())],
            body: vec![0, 255],
        };
        let text = serde_json::to_string(&request).unwrap();
        assert_eq!(
            text,
            r#"{"method":"POST","path":"/a?b=1","headers":[["x-tag","ÿ"]],"body":"AP8="}"#
        );
        let checked = request.check().unwrap();
        assert_eq!(checked.headers()["x-tag"].as_bytes(), [255]);
        let more = r#"{"method":"GET","path":"/","headers":[],"body":"","device":"x"}"#;
        assert!(serde_json::from_str::<HttpRequest>(more).is_err());
    }
}
