//! The relay server: daemons register over `/v1/daemon`, devices connect to
//! `/v1/device/{daemon_id}` and are routed to the daemon by channel numbers.
//! It forwards bytes it cannot read and limits abuse.

mod daemon_ws;
mod device_ws;
pub mod limits;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64};

use axum::Router;
use axum::routing::get;
use tokio::sync::mpsc;

use crate::frame::RelayFrame;
pub use limits::Limits;

/// One registered daemon.
pub(crate) struct DaemonLink {
    pub generation: u64,
    pub to_daemon: mpsc::Sender<RelayFrame>,
    pub devices: HashMap<u32, mpsc::Sender<Vec<u8>>>,
}

/// The relay's state.
pub struct Relay {
    pub(crate) daemons: Mutex<HashMap<String, DaemonLink>>,
    pub(crate) limits: limits::Guard,
    pub(crate) next_channel: AtomicU32,
    pub(crate) next_generation: AtomicU64,
}

impl Relay {
    pub fn new(limits: Limits) -> Arc<Relay> {
        Arc::new(Relay {
            daemons: Mutex::new(HashMap::new()),
            limits: limits::Guard::new(limits),
            next_channel: AtomicU32::new(1),
            next_generation: AtomicU64::new(1),
        })
    }

    /// Whether a daemon with this id is connected now.
    pub fn has_daemon(&self, id: &str) -> bool {
        self.daemons.lock().expect("relay lock").contains_key(id)
    }

    /// Drops a daemon's link (and its device channels); the daemon
    /// reconnects by itself. False when it is not connected.
    pub fn kick(&self, id: &str) -> bool {
        self.daemons
            .lock()
            .expect("relay lock")
            .remove(id)
            .is_some()
    }

    /// Open device channels of a daemon (0 when it is not connected).
    pub fn channels(&self, id: &str) -> usize {
        self.daemons
            .lock()
            .expect("relay lock")
            .get(id)
            .map_or(0, |l| l.devices.len())
    }

    /// Ids of the connected daemons.
    pub fn daemon_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .daemons
            .lock()
            .expect("relay lock")
            .keys()
            .cloned()
            .collect();
        ids.sort();
        ids
    }
}

/// The relay's routes.
pub fn router(relay: Arc<Relay>) -> Router {
    Router::new()
        .route("/v1/daemon", get(daemon_ws::upgrade))
        .route("/v1/device/{daemon}", get(device_ws::upgrade))
        .route("/health", get(|| async { "ok" }))
        .with_state(relay)
}

/// Serves the relay on a bound listener until the task is dropped.
pub async fn serve(listener: tokio::net::TcpListener, relay: Arc<Relay>) -> std::io::Result<()> {
    axum::serve(
        listener,
        router(relay).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

/// A relay on 127.0.0.1 with a free port, for tests and local runs; returns
/// its `ws://` URL and the relay state.
pub async fn spawn_local(limits: Limits) -> std::io::Result<(String, Arc<Relay>)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let relay = Relay::new(limits);
    tokio::spawn(serve(listener, relay.clone()));
    Ok((format!("ws://{addr}"), relay))
}
