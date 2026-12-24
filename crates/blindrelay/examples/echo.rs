//! The smallest daemon: it answers every call with what it got, and every line you type goes to
//! the connected devices as an event.
//!
//! `cargo run --example echo --features server` starts a relay of its own on this computer;
//! `… -- wss://relay.example` uses yours. The first line it prints is JSON with the pairing code.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use blindrelay::daemon::{self, DaemonConfig, Handler};
use blindrelay::devices::{DeviceInfo, MemoryDevices};
use blindrelay::envelope::{ApiEvent, ApiRequest, ApiResponse};
use blindrelay::keys::KeyPair;
use futures_util::future::BoxFuture;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::broadcast;

struct Echo {
    log: Mutex<Vec<ApiEvent>>,
    live: broadcast::Sender<ApiEvent>,
}

impl Echo {
    fn say(&self, text: &str) {
        let mut log = self.log.lock().expect("log");
        let event = ApiEvent {
            seq: log.len() as u64 + 1,
            data: json!({ "text": text }),
        };
        log.push(event.clone());
        let _ = self.live.send(event);
    }
}

impl Handler for Echo {
    fn request(&self, device: DeviceInfo, req: ApiRequest) -> BoxFuture<'static, ApiResponse> {
        Box::pin(async move {
            ApiResponse {
                status: 200,
                body: json!({
                    "device": device.name, "kind": device.kind,
                    "method": req.method, "path": req.path, "body": req.body,
                }),
            }
        })
    }

    fn events_since(&self, after: u64) -> Vec<ApiEvent> {
        let log = self.log.lock().expect("log");
        log.iter().filter(|e| e.seq > after).cloned().collect()
    }

    fn subscribe(&self) -> broadcast::Receiver<ApiEvent> {
        self.live.subscribe()
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let relay = match std::env::args().nth(1) {
        Some(host) => blindrelay::relay_url(&host),
        None => blindrelay::server::spawn_local(Default::default()).await?.0,
    };
    let echo = Arc::new(Echo {
        log: Mutex::default(),
        live: broadcast::channel(64).0,
    });
    // A real program keeps its key and its devices on disk.
    let daemon = daemon::spawn(DaemonConfig {
        relay,
        prefix: "echo1".into(),
        name: "Echo".into(),
        keys: KeyPair::generate(),
        handler: echo.clone(),
        devices: Arc::new(MemoryDevices::new()),
    });
    daemon.connected(Duration::from_secs(10)).await?;
    println!("{}", json!({ "code": daemon.offer(None).code }));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        echo.say(&line);
    }
    Ok(())
}
