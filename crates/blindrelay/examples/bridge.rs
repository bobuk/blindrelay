//! A program with two ordinary pages, an image, a form and redirects, opened from a phone or a
//! browser through the relay. It listens on no port.
//!
//! `cargo run -p blindrelay --example bridge --features bridge,server` starts a relay of its own;
//! `… -- ws://127.0.0.1:7373` uses yours. `--name "My computer"` names the program and
//! `--key-file bridge.key` keeps its key between runs.
//!
//! Every line it prints is JSON, and the first one has a pairing code. It reads commands: `pair`
//! prints a new code, `devices` lists the devices, `revoke <id>` ends one.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use blindrelay::bridge::http::{Method, Request, Response, StatusCode};
use blindrelay::bridge::{Bridge, HttpHandler};
use blindrelay::daemon::{self, DaemonConfig};
use blindrelay::devices::{DeviceInfo, DeviceStore, MemoryDevices};
use blindrelay::keys::KeyPair;
use futures_util::future::BoxFuture;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};

const PREFIX: &str = "bridge1";
const LOGO: &str = "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAJElEQVR42mP4dNAPjuTzY+AIlzjDINRAjCJk8cGoYTQeBoUGAEQUdZDpLosiAAAAAElFTkSuQmCC";
const STYLE: &str = "body { font: 1rem sans-serif; color: rgb(31, 111, 92); margin: 2rem }";
const SCRIPT: &str = "document.querySelector('#script').textContent = 'The script works.';";

struct Pages {
    name: String,
    /// How many times the form was handled.
    saved: AtomicU64,
}

impl Pages {
    fn answer(&self, device: &DeviceInfo, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let query = req.uri().query().unwrap_or_default();
        match (req.method(), req.uri().path()) {
            (&Method::GET, "/") => self.page(&format!(
                "<p>Hello, {}.</p><p id=script></p><img src=logo.png alt=logo>\
                 <p><a id=about href=about?from=home>About</a> <a id=old href=/old>Moved</a> \
                 <a id=outside href=/outside>Outside</a></p>\
                 <form method=post action=/save><input name=text aria-label=Text>\
                 <button>Save</button></form>",
                escape(&device.name)
            )),
            (&Method::GET, "/about") => self.page(&format!(
                "<p id=query>{}</p><p><a id=home href=/>Home</a></p>",
                escape(query)
            )),
            (&Method::POST, "/save") => {
                let count = self.saved.fetch_add(1, Ordering::Relaxed) + 1;
                say(&json!({ "saved": count }));
                let form = String::from_utf8_lossy(req.body());
                self.page(&format!(
                    "<p>Saved, number <b id=count>{count}</b>:</p><pre id=form>{}</pre>\
                     <p><a id=home href=/>Home</a></p>",
                    escape(&form)
                ))
            }
            (&Method::GET, "/old") => redirect("/about?from=old"),
            // The browser refuses this one: it leaves the program.
            (&Method::GET, "/outside") => redirect("https://other.example/"),
            (&Method::GET, "/style.css") => file("text/css", STYLE.into()),
            (&Method::GET, "/app.js") => file("text/javascript", SCRIPT.into()),
            (&Method::GET, "/logo.png") => {
                file("image/png", STANDARD.decode(LOGO).expect("a good image"))
            }
            _ => {
                let mut response = self.page("<p>No such page.</p>");
                *response.status_mut() = StatusCode::NOT_FOUND;
                response
            }
        }
    }

    fn page(&self, body: &str) -> Response<Vec<u8>> {
        let name = escape(&self.name);
        let html = format!(
            "<!doctype html><html lang=en><meta charset=utf-8><title>{name}</title>\
             <link rel=stylesheet href=/style.css><h1>{name}</h1>{body}\
             <script src=/app.js></script>"
        );
        file("text/html; charset=utf-8", html.into())
    }
}

impl HttpHandler for Pages {
    fn request(
        &self,
        device: DeviceInfo,
        request: Request<Vec<u8>>,
    ) -> BoxFuture<'static, Response<Vec<u8>>> {
        let response = self.answer(&device, &request);
        Box::pin(async move { response })
    }
}

fn file(kind: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    let response = Response::builder().header("content-type", kind);
    response.body(body).expect("a good response")
}

fn redirect(to: &str) -> Response<Vec<u8>> {
    let response = Response::builder().status(StatusCode::SEE_OTHER);
    let response = response.header("location", to).body(Vec::new());
    response.expect("a good response")
}

fn escape(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    text.replace('>', "&gt;").replace('"', "&quot;")
}

/// Prints one line for the person or the program that started this one.
fn say(line: &serde_json::Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

/// The key of the last run, or a new one. Only the owner may read the file.
fn keys(path: &Path) -> Result<KeyPair, Box<dyn std::error::Error>> {
    if let Ok(text) = std::fs::read_to_string(path) {
        let private = hex::decode(text.trim())?;
        let private = private.try_into().map_err(|_| "the key file is damaged")?;
        return Ok(KeyPair::from_private(private));
    }
    let keys = KeyPair::generate();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)?
        .write_all(hex::encode(keys.private).as_bytes())?;
    Ok(keys)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let level = std::env::var("RUST_LOG").ok().and_then(|l| l.parse().ok());
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(level.unwrap_or(tracing::Level::WARN))
        .init();
    let (mut relay, mut name, mut key) = (None, "Bridge example".to_string(), None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => name = args.next().ok_or("--name needs a name")?,
            "--key-file" => key = Some(args.next().ok_or("--key-file needs a path")?),
            host => relay = Some(blindrelay::relay_url(host)),
        }
    }
    let relay = match relay {
        Some(relay) => relay,
        None => blindrelay::server::spawn_local(Default::default()).await?.0,
    };
    let keys = match key {
        Some(path) => keys(Path::new(&path))?,
        None => KeyPair::generate(),
    };
    let pages = Arc::new(Pages {
        name: name.clone(),
        saved: AtomicU64::new(0),
    });
    // A real program keeps its devices on disk.
    let devices = Arc::new(MemoryDevices::new());
    let daemon = daemon::spawn(DaemonConfig {
        relay,
        prefix: PREFIX.into(),
        name,
        keys,
        handler: Arc::new(Bridge::new(pages)),
        devices: devices.clone(),
    });
    daemon.connected(Duration::from_secs(10)).await?;
    say(&json!({ "code": daemon.offer(None).code }));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        match line.split_once(' ').unwrap_or((&line, "")) {
            ("pair", _) => say(&json!({ "code": daemon.offer(None).code })),
            ("devices", _) => {
                let all = devices.list().into_iter();
                let all = all.map(|d| json!({"id": d.id, "name": d.name, "revoked": d.revoked}));
                say(&json!({ "devices": all.collect::<Vec<_>>() }));
            }
            ("revoke", id) => say(&json!({ "revoked": daemon.revoke(id.trim()) })),
            _ => say(&json!({ "commands": ["pair", "devices", "revoke <id>"] })),
        }
    }
    Ok(())
}
