//! The daemon side: one outgoing WebSocket to the relay, kept up with
//! reconnects. The daemon wiring gives it a [`Handler`] (its API and event
//! stream) and a [`DeviceStore`]; it gets a [`DaemonHandle`] to make pairing
//! codes and revoke devices.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use crate::channel::{self, Shared};
use crate::devices::{DeviceInfo, DeviceStore};
use crate::envelope::{ApiEvent, ApiRequest, ApiResponse};
use crate::frame::RelayFrame;
use crate::keys::KeyPair;
use crate::pairing::{OFFER_TTL, PairingCode};
use crate::replay::ReplayCache;
use crate::socket::{self, CONNECT, Client, Keepalive};
use crate::{Error, Result};

/// What the daemon answers on its encrypted sessions.
pub trait Handler: Send + Sync + 'static {
    /// One API call of a paired device. The handler decides what the
    /// device may do.
    fn request(&self, device: DeviceInfo, req: ApiRequest) -> BoxFuture<'static, ApiResponse>;
    /// Events after `after`, oldest first (the replay for a resume).
    fn events_since(&self, after: u64) -> Vec<ApiEvent>;
    /// New events as they happen.
    fn subscribe(&self) -> broadcast::Receiver<ApiEvent>;
}

/// How the daemon reaches the relay.
pub struct DaemonConfig {
    /// The relay URL, see [`crate::relay_url`].
    pub relay: String,
    /// The prefix of the pairing codes, one per product: letters, digits, `-` (`notes1`).
    pub prefix: String,
    /// The daemon's name, sent to devices in the welcome.
    pub name: String,
    pub keys: KeyPair,
    pub handler: Arc<dyn Handler>,
    pub devices: Arc<dyn DeviceStore>,
}

/// The state of the link to the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Connected,
}

/// A pairing offer: one device can pair with it, once and before it expires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The id the [`DeviceStore`] sees when the offer is made and when a device pairs with it:
    /// keep here what that device may open.
    pub id: String,
    /// The text of the QR code. It holds the secret: do not log it.
    pub code: String,
    /// Unix seconds.
    pub expires: u64,
}

/// The running daemon client.
pub struct DaemonHandle {
    id: String,
    prefix: String,
    relay: String,
    public: [u8; 32],
    shared: Arc<Shared>,
    link: watch::Receiver<Link>,
    task: tokio::task::JoinHandle<()>,
}

/// Starts the client; it reconnects by itself until the handle is dropped.
pub fn spawn(cfg: DaemonConfig) -> DaemonHandle {
    let (revoked, _) = broadcast::channel(16);
    let shared = Arc::new(Shared {
        keys: cfg.keys.clone(),
        name: cfg.name.clone(),
        handler: cfg.handler,
        devices: cfg.devices,
        replay: ReplayCache::new(),
        revoked,
    });
    let (link_tx, link) = watch::channel(Link::Connecting);
    let task = tokio::spawn(keep_up(cfg.relay.clone(), shared.clone(), link_tx));
    DaemonHandle {
        id: crate::keys::daemon_id(&cfg.keys.public),
        prefix: cfg.prefix,
        relay: cfg.relay,
        public: cfg.keys.public,
        shared,
        link,
        task,
    }
}

impl DaemonHandle {
    /// The id devices reach this daemon by.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// A new one-time offer, valid for `ttl` seconds ([`OFFER_TTL`] by default).
    pub fn offer(&self, ttl: Option<u64>) -> Offer {
        let code = PairingCode::fresh(self.public, &self.relay);
        let expires = crate::now_secs() + ttl.unwrap_or(OFFER_TTL);
        self.shared
            .devices
            .put_offer(&code.offer_id(), code.secret, expires);
        Offer {
            id: code.offer_id(),
            code: code.to_text(&self.prefix),
            expires,
        }
    }

    /// Revokes a device and ends its live sessions.
    pub fn revoke(&self, device_id: &str) -> bool {
        let known = self.shared.devices.revoke(device_id);
        let _ = self.shared.revoked.send(device_id.to_string());
        known
    }

    /// Waits until the relay link is up.
    pub async fn connected(&self, within: Duration) -> Result<()> {
        let mut link = self.link.clone();
        tokio::time::timeout(within, link.wait_for(|l| *l == Link::Connected))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Closed)?;
        Ok(())
    }
}

impl Drop for DaemonHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn keep_up(relay: String, shared: Arc<Shared>, link: watch::Sender<Link>) {
    let mut backoff = Duration::from_millis(50);
    loop {
        let _ = link.send(Link::Connecting);
        match connect_once(&relay, &shared, &link).await {
            Ok(()) => backoff = Duration::from_millis(50),
            Err(e) => tracing::debug!("relay link: {e}"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(3));
    }
}

async fn connect_once(relay: &str, shared: &Arc<Shared>, link: &watch::Sender<Link>) -> Result<()> {
    let mut ws = socket::connect(format!("{relay}/v1/daemon"), Keepalive::default()).await?;
    tokio::time::timeout(CONNECT, register(&mut ws, shared))
        .await
        .map_err(|_| Error::Timeout)??;
    let _ = link.send(Link::Connected);

    let (out_tx, mut out_rx) = mpsc::channel::<RelayFrame>(256);
    let mut channels: HashMap<u32, mpsc::Sender<Vec<u8>>> = HashMap::new();
    loop {
        tokio::select! {
            frame = next_frame(&mut ws) => match frame? {
                RelayFrame::Open { ch } => {
                    let (tx, rx) = mpsc::channel(64);
                    channels.insert(ch, tx);
                    tokio::spawn(channel::run(ch, shared.clone(), rx, out_tx.clone()));
                }
                RelayFrame::Data { ch, bytes } => {
                    // A channel that cannot keep up ends; it never holds the other channels.
                    if let Some(tx) = channels.get(&ch) && tx.try_send(bytes).is_err() {
                        channels.remove(&ch);
                        ws.send(Message::Binary(RelayFrame::Close { ch }.encode().into())).await?;
                    }
                }
                RelayFrame::Close { ch } => { channels.remove(&ch); }
                _ => return Err(Error::Frame("unexpected frame")),
            },
            Some(frame) = out_rx.recv() => {
                if let RelayFrame::Close { ch } = frame { channels.remove(&ch); }
                ws.send(Message::Binary(frame.encode().into())).await?;
            }
        }
    }
}

async fn register(ws: &mut Client, shared: &Shared) -> Result<()> {
    let challenge = next_frame(ws).await?;
    let RelayFrame::Challenge { eph, nonce } = challenge else {
        return Err(Error::Frame("expected a challenge"));
    };
    let mac = crate::proof::answer(&shared.keys, &eph, &nonce);
    let register = RelayFrame::Register {
        key: shared.keys.public,
        mac,
    };
    ws.send(Message::Binary(register.encode().into())).await?;
    let RelayFrame::Registered { .. } = next_frame(ws).await? else {
        return Err(Error::Frame("expected registered"));
    };
    Ok(())
}

async fn next_frame(ws: &mut Client) -> Result<RelayFrame> {
    loop {
        match ws.recv().await? {
            Message::Binary(b) => return RelayFrame::decode(&b),
            Message::Close(_) => return Err(Error::Closed),
            _ => continue,
        }
    }
}
