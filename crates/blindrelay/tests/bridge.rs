//! HTTP requests through a real relay, a daemon with a [`Bridge`] and two devices.
mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use blindrelay::bridge::http::{HeaderValue, Request, Response, StatusCode};
use blindrelay::bridge::{Bridge, HttpHandler, HttpRequest, HttpResponse};
use blindrelay::daemon::{self, DaemonConfig, DaemonHandle};
use blindrelay::device::{self, DeviceSession};
use blindrelay::devices::{DeviceInfo, MemoryDevices};
use blindrelay::keys::KeyPair;
use blindrelay::server::{self, Limits};
use blindrelay::{Error, HTTP_PATH, MAX_MESSAGE};
use common::*;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};

/// Keeps what it got and answers what the path asks for. Only the owner may post.
struct Pages {
    devices: Arc<MemoryDevices>,
    /// What an offer allows, by its id.
    owners: Mutex<Vec<String>>,
    seen: Mutex<Vec<Request<Vec<u8>>>>,
    sizes: Mutex<HashMap<String, usize>>,
}

impl HttpHandler for Pages {
    fn request(
        &self,
        device: DeviceInfo,
        request: Request<Vec<u8>>,
    ) -> BoxFuture<'static, Response<Vec<u8>>> {
        let offer = self.devices.offer_of(&device.id).unwrap_or_default();
        let owner = self.owners.lock().unwrap().contains(&offer);
        let mut response = Response::new(request.body().clone());
        let headers = response.headers_mut();
        headers.append("x-tag", HeaderValue::from_static("one"));
        headers.append("x-tag", HeaderValue::from_static("two"));
        headers.append("x-bytes", HeaderValue::from_bytes(&[0xe9]).unwrap());
        headers.append("set-cookie", HeaderValue::from_static("a=b"));
        headers.append("connection", HeaderValue::from_static("close"));
        *response.status_mut() = StatusCode::IM_A_TEAPOT;
        match request.uri().path() {
            "/moved" => {
                *response.status_mut() = StatusCode::FOUND;
                let to = request.uri().query().unwrap().parse().unwrap();
                response.headers_mut().insert("location", to);
            }
            "/size" => {
                let size = self.sizes.lock().unwrap()["/size"];
                *response.body_mut() = vec![b'x'; size];
                *response.headers_mut() = Default::default();
            }
            "/private" if !owner => *response.status_mut() = StatusCode::FORBIDDEN,
            _ => {}
        }
        self.seen.lock().unwrap().push(request);
        Box::pin(async move { response })
    }
}

struct Bridged {
    pages: Arc<Pages>,
    daemon: DaemonHandle,
    relay: String,
    key: [u8; 32],
}

impl Bridged {
    async fn start(with_api: bool) -> Bridged {
        let (relay, _) = server::spawn_local(Limits::default()).await.unwrap();
        let keys = KeyPair::generate();
        let devices = Arc::new(MemoryDevices::new());
        let pages = Arc::new(Pages {
            devices: devices.clone(),
            owners: Mutex::default(),
            seen: Mutex::default(),
            sizes: Mutex::default(),
        });
        let bridge = match with_api {
            true => Bridge::with_api(pages.clone(), TestApi::new()),
            false => Bridge::new(pages.clone()),
        };
        let daemon = daemon::spawn(DaemonConfig {
            relay: relay.clone(),
            prefix: PREFIX.into(),
            name: "test".into(),
            keys: keys.clone(),
            handler: Arc::new(bridge),
            devices,
        });
        daemon.connected(WAIT).await.unwrap();
        Bridged {
            pages,
            daemon,
            relay,
            key: keys.public,
        }
    }

    async fn device(&self, owner: bool) -> DeviceSession {
        let offer = self.daemon.offer(None);
        if owner {
            self.pages.owners.lock().unwrap().push(offer.id);
        }
        let key = KeyPair::generate();
        device::pair(PREFIX, &offer.code, &key, "phone", "phone")
            .await
            .unwrap();
        device::connect(&self.relay, &self.key, &key).await.unwrap()
    }

    fn seen(&self) -> usize {
        self.pages.seen.lock().unwrap().len()
    }
}

fn request(method: &str, path: &str) -> HttpRequest {
    HttpRequest {
        method: method.into(),
        path: path.into(),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

async fn raw(s: &DeviceSession, req: &HttpRequest) -> (u16, Value) {
    let body = serde_json::to_value(req).unwrap();
    let r = s.request("POST", HTTP_PATH, Some(body)).await.unwrap();
    (r.status, r.body)
}

async fn call(s: &DeviceSession, req: &HttpRequest) -> HttpResponse {
    let (status, body) = raw(s, req).await;
    assert_eq!(status, 200, "{body}");
    serde_json::from_value(body).unwrap()
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.into(), value.into())
}

#[tokio::test]
async fn a_request_arrives_exactly_and_so_does_its_answer() {
    let b = Bridged::start(false).await;
    let s = b.device(true).await;
    let every_byte: Vec<u8> = (0..=255).collect();
    let sent = HttpRequest {
        headers: vec![
            pair("Content-Type", "application/x-thing; a=1"),
            pair("X-Many", "one"),
            pair("X-Many", "two"),
            pair("x-bytes", "é"),
        ],
        body: every_byte.clone(),
        ..request("PATCH", "/a%20b/c?x=1&x=2&y=%2F")
    };
    let got = call(&s, &sent).await;
    assert_eq!((got.status, &got.body), (418, &every_byte));
    assert_eq!(
        got.headers,
        [
            pair("x-tag", "one"),
            pair("x-tag", "two"),
            pair("x-bytes", "é")
        ],
        "repeated headers stay, cookies and connection headers go"
    );
    let seen = b.pages.seen.lock().unwrap();
    let seen = &seen[0];
    assert_eq!(seen.method(), "PATCH");
    assert_eq!(seen.uri().to_string(), "/a%20b/c?x=1&x=2&y=%2F");
    assert_eq!(seen.headers()["content-type"], "application/x-thing; a=1");
    let many: Vec<_> = seen.headers().get_all("x-many").iter().collect();
    assert_eq!(many, ["one", "two"]);
    assert_eq!(seen.headers()["x-bytes"].as_bytes(), [0xe9]);
    assert_eq!(seen.body(), &every_byte);
    assert_eq!(seen.headers().len(), 4, "nothing is added");
}

#[tokio::test]
async fn two_devices_have_their_own_permissions() {
    let b = Bridged::start(false).await;
    let (owner, guest) = (b.device(true).await, b.device(false).await);
    let private = request("POST", "/private");
    assert_eq!(call(&owner, &private).await.status, 418);
    assert_eq!(call(&guest, &private).await.status, 403);
    assert_eq!(call(&owner, &private).await.status, 418);
}

#[tokio::test]
async fn other_targets_and_spoofed_headers_are_refused_and_nothing_is_fetched() {
    // Nobody may ever ask this server.
    let sentinel = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = sentinel.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    tokio::spawn(async move {
        while sentinel.accept().await.is_ok() {
            count.fetch_add(1, Ordering::SeqCst);
        }
    });

    let b = Bridged::start(false).await;
    let s = b.device(true).await;
    for target in [
        format!("http://{at}/"),
        format!("//{at}/"),
        format!("/\\{at}/"),
        at.to_string(),
        "*".into(),
        "/.blindrelay/http".into(),
    ] {
        let got = raw(&s, &request("GET", &target)).await;
        assert_eq!(got, (400, json!({"rule": "bridge.target"})), "{target}");
    }
    for method in ["CONNECT", "TRACE", "", "G T"] {
        let got = raw(&s, &request(method, "/")).await;
        assert_eq!(
            got,
            (400, json!({"rule": "bridge.http_method"})),
            "{method}"
        );
    }
    for name in [
        "Host",
        "Connection",
        "Transfer-Encoding",
        "Content-Length",
        "Cookie",
        "Forwarded",
        "X-Forwarded-For",
        "X-Forwarded-Host",
        "X-Real-IP",
        "X-Original-URL",
        "X-HTTP-Method-Override",
        "X-Device-Id",
        "X-Blindrelay-Device",
        "Remote-User",
        "bad name",
    ] {
        let mut req = request("GET", "/");
        req.headers.push(pair(name, &at.to_string()));
        let got = raw(&s, &req).await;
        assert_eq!(got, (400, json!({"rule": "bridge.header"})), "{name}");
    }
    let mut req = request("GET", "/");
    req.headers.push(pair("x-split", "a\r\nhost: b"));
    assert_eq!(raw(&s, &req).await.1, json!({"rule": "bridge.header"}));
    assert_eq!(b.seen(), 0, "the program saw a refused request");

    // An address in the query is only text, and a redirect goes back as it is.
    let to = format!("http://{at}/next");
    let moved = call(&s, &request("GET", &format!("/moved?{to}"))).await;
    assert_eq!(moved.status, 302);
    assert!(moved.headers.contains(&pair("location", &to)));
    assert_eq!(b.seen(), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 0, "somebody asked the address");
}

#[tokio::test]
async fn a_wrong_call_says_why_and_other_calls_go_to_the_api() {
    let b = Bridged::start(true).await;
    let s = b.device(true).await;
    let r = s.request("GET", HTTP_PATH, None).await.unwrap();
    assert_eq!(
        (r.status, r.body),
        (405, json!({"rule": "bridge.call_method"}))
    );
    let shape = json!({"method": "GET", "path": "/", "headers": [], "body": "not base64!"});
    for body in [None, Some(json!({"path": "/"})), Some(shape)] {
        let r = s.request("POST", HTTP_PATH, body).await.unwrap();
        assert_eq!((r.status, r.body), (400, json!({"rule": "bridge.body"})));
    }
    let r = s.request("GET", "/api", None).await.unwrap();
    assert_eq!((r.status, &r.body["path"]), (200, &json!("/api")));

    let alone = Bridged::start(false).await;
    let s = alone.device(true).await;
    assert_eq!(s.request("GET", "/api", None).await.unwrap().status, 404);
    let mut events = s.subscribe(0).await.unwrap();
    assert_eq!(call(&s, &request("GET", "/")).await.status, 418);
    assert!(events.try_recv().is_err());
}

/// A request whose whole message has exactly `total` bytes. The base64 grows by four, the path
/// takes the rest.
fn request_of(total: usize, id: u64) -> HttpRequest {
    let mut req = request("POST", "/");
    let size = |req: &HttpRequest| {
        let msg =
            json!({"t": "request", "id": id, "method": "POST", "path": HTTP_PATH, "body": req});
        serde_json::to_vec(&msg).unwrap().len()
    };
    let room = total - size(&req);
    req.body = vec![7; room / 4 * 3];
    req.path.push_str(&"p".repeat(room % 4));
    assert_eq!(size(&req), total);
    req
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_16_mib_arrives_and_one_byte_more_is_an_error() {
    let b = Bridged::start(false).await;
    let s = b.device(true).await;
    let over = serde_json::to_value(request_of(MAX_MESSAGE + 1, 1)).unwrap();
    let refused = s.request("POST", HTTP_PATH, Some(over)).await;
    assert!(matches!(refused, Err(Error::TooLarge)), "{refused:?}");
    assert_eq!(b.seen(), 0, "it was sent");

    // Its answer would be over the limit, so the path answers with something short.
    let mut full = request_of(MAX_MESSAGE, 2);
    b.pages.sizes.lock().unwrap().insert("/size".into(), 2);
    let extra = full.path.len() + 4 - "/size".len();
    full.body.truncate(full.body.len() - 3);
    full.path = format!("/size{}", "?ppppppp".get(..extra).unwrap());
    assert_eq!(call(&s, &full).await.body, b"xx");
    assert_eq!(b.pages.seen.lock().unwrap()[0].body(), &full.body);
    assert!(!s.ended());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_response_of_16_mib_arrives_and_one_byte_more_is_an_error() {
    let b = Bridged::start(false).await;
    let s = b.device(true).await;
    // The message of an answer with this many bytes and one header to fill the rest.
    let empty = json!({"t": "response", "id": 1, "status": 200,
        "body": {"status": 418, "headers": [], "body": ""}});
    let room = MAX_MESSAGE - serde_json::to_vec(&empty).unwrap().len();
    let fits = room / 4 * 3;
    b.pages.sizes.lock().unwrap().insert("/size".into(), fits);
    let got = call(&s, &request("GET", "/size")).await;
    assert_eq!(got.body.len(), fits);
    assert_eq!(STANDARD.encode(&got.body).len(), room / 4 * 4);

    b.pages
        .sizes
        .lock()
        .unwrap()
        .insert("/size".into(), fits + 1);
    let (status, body) = raw(&s, &request("GET", "/size")).await;
    assert_eq!((status, body), (413, json!({"rule": "relay.too_large"})));
    // The session goes on.
    assert!(!s.ended());
    assert_eq!(call(&s, &request("GET", "/")).await.status, 418);
}
