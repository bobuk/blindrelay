//! A relay, a daemon with a test API and helpers, all in one process.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blindrelay::daemon::{self, DaemonConfig, DaemonHandle, Handler};
use blindrelay::devices::{DeviceInfo, MemoryDevices};
use blindrelay::envelope::{ApiEvent, ApiRequest, ApiResponse};
use blindrelay::keys::KeyPair;
use blindrelay::server::{self, Limits, Relay};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot};

/// The prefix of the test product.
pub const PREFIX: &str = "test1";
pub const WAIT: Duration = Duration::from_secs(10);

/// An API that echoes requests and keeps an event log.
pub struct TestApi {
    log: Mutex<Vec<ApiEvent>>,
    tx: broadcast::Sender<ApiEvent>,
    holds: Mutex<HashMap<String, Hold>>,
}

/// The daemon side of a held call.
struct Hold {
    started: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
    answered: oneshot::Sender<()>,
}

/// The test side of a held call: the call came, let it answer, it answered.
pub struct Held {
    pub started: oneshot::Receiver<()>,
    pub release: oneshot::Sender<()>,
    pub answered: oneshot::Receiver<()>,
}

impl TestApi {
    pub fn new() -> Arc<TestApi> {
        Arc::new(TestApi {
            log: Mutex::new(Vec::new()),
            tx: broadcast::channel(64).0,
            holds: Mutex::new(HashMap::new()),
        })
    }

    /// Holds the answer of the next call to `path` until the test releases it.
    pub fn hold(&self, path: &str) -> Held {
        let (started, started_rx) = oneshot::channel();
        let (release_tx, release) = oneshot::channel();
        let (answered, answered_rx) = oneshot::channel();
        let hold = Hold {
            started,
            release,
            answered,
        };
        self.holds.lock().unwrap().insert(path.into(), hold);
        Held {
            started: started_rx,
            release: release_tx,
            answered: answered_rx,
        }
    }

    /// Adds an event and returns its sequence number.
    pub fn emit(&self, data: Value) -> u64 {
        let mut log = self.log.lock().unwrap();
        let seq = log.len() as u64 + 1;
        let e = ApiEvent { seq, data };
        log.push(e.clone());
        let _ = self.tx.send(e);
        seq
    }
}

impl Handler for TestApi {
    fn request(&self, device: DeviceInfo, req: ApiRequest) -> BoxFuture<'static, ApiResponse> {
        let hold = self.holds.lock().unwrap().remove(&req.path);
        Box::pin(async move {
            if let Some(h) = hold {
                let _ = h.started.send(());
                let _ = h.release.await;
                let _ = h.answered.send(());
            }
            ApiResponse {
                status: 200,
                body: json!({"method": req.method, "path": req.path, "body": req.body, "device": device.name}),
            }
        })
    }
    fn events_since(&self, after: u64) -> Vec<ApiEvent> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.seq > after)
            .cloned()
            .collect()
    }
    fn subscribe(&self) -> broadcast::Receiver<ApiEvent> {
        self.tx.subscribe()
    }
}

pub struct World {
    pub relay_url: String,
    pub relay: Arc<Relay>,
    pub daemon: DaemonHandle,
    pub daemon_key: [u8; 32],
    pub api: Arc<TestApi>,
    pub devices: Arc<MemoryDevices>,
}

/// A relay on a free port and a daemon connected to it.
pub async fn world(limits: Limits) -> World {
    let (relay_url, relay) = server::spawn_local(limits).await.unwrap();
    let keys = KeyPair::generate();
    let api = TestApi::new();
    let devices = Arc::new(MemoryDevices::new());
    let daemon = daemon::spawn(DaemonConfig {
        relay: relay_url.clone(),
        prefix: PREFIX.into(),
        name: "test".into(),
        keys: keys.clone(),
        handler: api.clone(),
        devices: devices.clone(),
    });
    daemon.connected(WAIT).await.unwrap();
    World {
        relay_url,
        relay,
        daemon,
        daemon_key: keys.public,
        api,
        devices,
    }
}

/// Waits until `f` holds, checking every 10 ms, up to `WAIT`.
pub async fn eventually(mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition never held"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
