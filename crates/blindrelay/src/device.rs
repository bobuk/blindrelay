//! The device side in Rust, and the model the browser package follows: pair
//! with a code, open a session, call the API and follow the event stream.
//!
//! Streams: with an API 2 daemon one session has one stream, and a new
//! `subscribe` replaces it on the same session (`Resubscribe`). An API 1
//! daemon keeps one plain `Subscribe` per channel, so the first stream uses
//! this session and every later one opens an ordinary session of its own with
//! the same paired key; that session closes when its receiver is dropped.

mod pump;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::envelope::{ApiEvent, ApiResponse, DaemonMsg, DeviceMsg};
use crate::keys::KeyPair;
use crate::noise::{self, Hello1, Hello2};
use crate::pairing::PairingCode;
use crate::session::{self, Session};
use crate::socket::{self, CONNECT, Client as Ws, Keepalive};
use crate::{Error, Result};

/// The time limit of [`DeviceSession::request`].
pub const REQUEST: Duration = Duration::from_secs(60);

/// What a pairing gives the device to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paired {
    pub daemon: [u8; 32],
    pub relay: String,
    pub device_id: String,
    pub api: u32,
}

/// Pairs this device with the daemon of a code. `prefix` is the product's, `name` and `kind` are
/// what the daemon shows in its list of devices.
pub async fn pair(
    prefix: &str,
    code: &str,
    device: &KeyPair,
    name: &str,
    kind: &str,
) -> Result<Paired> {
    let code = PairingCode::parse(prefix, code)?;
    let mut hello = Hello1::now();
    hello.offer = Some(code.offer_id());
    hello.name = Some(name.to_string());
    hello.kind = Some(kind.to_string());
    let hs = noise::initiator(noise::PAIR, device, &code.daemon, Some(&code.secret))?;
    let target = Target {
        relay: code.relay.clone(),
        daemon: code.daemon,
        device: device.clone(),
        keepalive: Keepalive::default(),
    };
    let s = open(&target, noise::KIND_PAIR, hs, &hello).await?;
    let paired = Paired {
        daemon: code.daemon,
        relay: code.relay,
        device_id: s.device_id.clone(),
        api: s.api,
    };
    Ok(paired)
}

/// Opens a session with a daemon this device is paired with.
pub async fn connect(relay: &str, daemon: &[u8; 32], device: &KeyPair) -> Result<DeviceSession> {
    connect_with(relay, daemon, device, Keepalive::default()).await
}

/// [`connect`] with its own Ping and idle times.
pub async fn connect_with(
    relay: &str,
    daemon: &[u8; 32],
    device: &KeyPair,
    keepalive: Keepalive,
) -> Result<DeviceSession> {
    let target = Target {
        relay: relay.into(),
        daemon: *daemon,
        device: device.clone(),
        keepalive,
    };
    session(target).await
}

async fn session(target: Target) -> Result<DeviceSession> {
    let hs = noise::initiator(noise::SESSION, &target.device, &target.daemon, None)?;
    open(&target, noise::KIND_SESSION, hs, &Hello1::now()).await
}

/// Where a session goes: kept to open more sessions for an API 1 daemon.
#[derive(Clone)]
struct Target {
    relay: String,
    daemon: [u8; 32],
    device: KeyPair,
    keepalive: Keepalive,
}

pub(crate) enum Command {
    Request(DeviceMsg),
    Subscribe(u64, mpsc::Sender<ApiEvent>),
    /// The only stream of a session opened for it; the session ends with it.
    Dedicated(u64, mpsc::Sender<ApiEvent>),
}

/// Replies the session waits for, by request id.
pub(crate) type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<ApiResponse>>>>;

/// A live session with a daemon.
pub struct DeviceSession {
    pub device_id: String,
    /// The daemon's name from the welcome.
    pub daemon_name: String,
    /// The daemon's API version.
    pub api: u32,
    target: Target,
    /// The first stream went to this session (matters with an API 1 daemon).
    subscribed: AtomicBool,
    next_id: AtomicU64,
    pending: Pending,
    commands: mpsc::Sender<Command>,
    ended: Arc<AtomicBool>,
    revoked: Arc<AtomicBool>,
}

impl DeviceSession {
    /// Calls the daemon API, waiting at most [`REQUEST`].
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<ApiResponse> {
        self.request_with_timeout(method, path, body, REQUEST).await
    }

    /// Calls the daemon API, waiting at most `limit` (the time in the command
    /// queue counts). A call that timed out fails alone: its reply is dropped
    /// when it comes, and the session, other calls and the stream go on. A
    /// timed out request may still have run on the daemon. A call over
    /// [`crate::MAX_MESSAGE`] is [`Error::TooLarge`] and is not sent.
    pub async fn request_with_timeout(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        limit: Duration,
    ) -> Result<ApiResponse> {
        if self.ended() {
            return Err(Error::Closed);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = DeviceMsg::Request {
            id,
            method: method.into(),
            path: path.into(),
            body,
        };
        session::check_size(&msg)?;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("pending").insert(id, tx);
        let call = async {
            self.commands
                .send(Command::Request(msg))
                .await
                .map_err(|_| Error::Closed)?;
            rx.await.map_err(|_| Error::Closed)
        };
        let result = tokio::time::timeout(limit, call)
            .await
            .unwrap_or(Err(Error::Timeout));
        if result.is_err() {
            self.pending.lock().expect("pending").remove(&id);
        }
        result
    }

    /// Events after `after`, then every new one, until the stream ends: the
    /// session ends, a later `subscribe` replaces it (API 2), or the receiver
    /// falls 256 events behind (it ends at its last event and can resume).
    pub async fn subscribe(&self, after: u64) -> Result<mpsc::Receiver<ApiEvent>> {
        let (tx, rx) = mpsc::channel(256);
        let first = !self.subscribed.swap(true, Ordering::AcqRel);
        if self.common_api() < 2 && !first {
            // An API 1 daemon mixes old frames into a second stream of one channel.
            let extra = session(self.target.clone()).await?;
            extra
                .commands
                .send(Command::Dedicated(after, tx))
                .await
                .map_err(|_| Error::Closed)?;
            return Ok(rx);
        }
        self.commands
            .send(Command::Subscribe(after, tx))
            .await
            .map_err(|_| Error::Closed)?;
        Ok(rx)
    }

    /// The version both sides speak.
    pub fn common_api(&self) -> u32 {
        crate::common_api(crate::API_VERSION, self.api)
    }

    /// Whether the session ended (the daemon, the relay or the network).
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// Whether the daemon revoked this device.
    pub fn revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }
}

async fn open(
    target: &Target,
    kind: u8,
    hs: snow::HandshakeState,
    hello: &Hello1,
) -> Result<DeviceSession> {
    let id = crate::keys::daemon_id(&target.daemon);
    let ws = socket::connect(format!("{}/v1/device/{id}", target.relay), target.keepalive).await?;
    tokio::time::timeout(CONNECT, handshake(ws, target, kind, hs, hello))
        .await
        .map_err(|_| Error::Timeout)?
}

async fn handshake(
    mut ws: Ws,
    target: &Target,
    kind: u8,
    mut hs: snow::HandshakeState,
    hello: &Hello1,
) -> Result<DeviceSession> {
    let mut first = vec![kind];
    first.extend(noise::write(&mut hs, hello)?);
    ws.send(Message::Binary(first.into())).await?;
    let msg2 = pump::recv(&mut ws).await?;
    let _: Hello2 = noise::read(&mut hs, &msg2)?;
    let mut session = Session::new(hs.into_transport_mode()?);
    let hello = DeviceMsg::Hello {
        api: crate::API_VERSION,
    };
    pump::send(&mut ws, &mut session, &hello).await?;
    let (device_id, daemon_name, api) = loop {
        match session.open::<DaemonMsg>(&pump::recv(&mut ws).await?)? {
            Some(DaemonMsg::Welcome { device, name, api }) => break (device, name, api),
            Some(DaemonMsg::Refused { reason }) => return Err(Error::Refused(reason)),
            Some(_) => return Err(Error::Frame("expected welcome")),
            None => continue,
        }
    };
    let (commands, rx) = mpsc::channel(64);
    let ended = Arc::new(AtomicBool::new(false));
    let revoked = Arc::new(AtomicBool::new(false));
    let pending = Pending::default();
    tokio::spawn(pump::run(pump::Pump {
        ws,
        session,
        commands: rx,
        pending: pending.clone(),
        ended: ended.clone(),
        revoked: revoked.clone(),
        api: crate::common_api(crate::API_VERSION, api),
    }));
    Ok(DeviceSession {
        device_id,
        daemon_name,
        api,
        target: target.clone(),
        subscribed: AtomicBool::new(false),
        next_id: AtomicU64::new(1),
        pending,
        commands,
        ended,
        revoked,
    })
}
