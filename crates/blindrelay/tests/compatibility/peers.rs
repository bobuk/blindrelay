//! Test peers that speak a fixed API version over the real relay. With API 1
//! they are strict: they know only the v1 messages, and an unknown one ends
//! the channel, as the v1 code does. With API 2 they know `Resubscribe` and
//! `Subscribed`. Both record what the other side sent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::common::PREFIX;
use blindrelay::envelope::{DaemonMsg, DeviceMsg};
use blindrelay::frame::RelayFrame;
use blindrelay::keys::KeyPair;
use blindrelay::noise::{self, Hello1, Hello2};
use blindrelay::pairing::PairingCode;
use blindrelay::session::Session;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A device message of API 1, as the v1 code had it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum V1Device {
    Hello {
        api: u32,
    },
    Request {
        id: u64,
        method: String,
        path: String,
        #[serde(default)]
        body: Option<Value>,
    },
    Subscribe {
        after: u64,
    },
}

/// A daemon message of API 1, as the v1 code had it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum V1Daemon {
    Welcome {
        api: u32,
        device: String,
        #[serde(default)]
        name: String,
    },
    Response {
        id: u64,
        status: u16,
        body: Value,
    },
    Event {
        seq: u64,
        data: Value,
    },
    Revoked,
    Refused {
        reason: String,
    },
}

/// Decodes a device message the way a daemon of `api` does; `None` when it
/// does not know it.
fn device_msg(api: u32, session: &mut Session, wire: &[u8]) -> Option<Value> {
    let v = if api == 1 {
        serde_json::to_value(session.open::<V1Device>(wire).ok()??).ok()?
    } else {
        serde_json::to_value(session.open::<DeviceMsg>(wire).ok()??).ok()?
    };
    Some(v)
}

// ---------------------------------------------------------------------------
// The daemon peer.

/// One device channel of the daemon peer.
#[derive(Default)]
struct Chan {
    session: Option<Session>,
    /// The last event sent on the stream of this channel, when it has one.
    stream: Option<u64>,
}

#[derive(Default)]
struct Book {
    log: Vec<Value>,
    /// What each channel's device sent, in order.
    commands: Vec<(u32, Value)>,
    closed: Vec<u32>,
}

/// A daemon of a fixed API version, reached through the relay.
pub struct DaemonPeer {
    pub id: String,
    pub public: [u8; 32],
    book: Arc<Mutex<Book>>,
    live: broadcast::Sender<u64>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for DaemonPeer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl DaemonPeer {
    pub async fn start(relay: &str, api: u32) -> DaemonPeer {
        let keys = KeyPair::generate();
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("{relay}/v1/daemon"))
            .await
            .unwrap();
        let RelayFrame::Challenge { eph, nonce } = frame(&mut ws).await else {
            panic!("expected a challenge")
        };
        let mac = blindrelay::proof::answer(&keys, &eph, &nonce);
        let register = RelayFrame::Register {
            key: keys.public,
            mac,
        };
        ws.send(Message::Binary(register.encode().into()))
            .await
            .unwrap();
        let RelayFrame::Registered { id } = frame(&mut ws).await else {
            panic!("expected registered")
        };
        let book = Arc::new(Mutex::new(Book::default()));
        let (live, _) = broadcast::channel(64);
        let task = tokio::spawn(serve(ws, keys.clone(), api, book.clone(), live.subscribe()));
        DaemonPeer {
            id,
            public: keys.public,
            book,
            live,
            task,
        }
    }

    /// Adds an event to the log and sends it to every stream.
    pub fn emit(&self, data: Value) -> u64 {
        let seq = {
            let mut b = self.book.lock().unwrap();
            b.log.push(data);
            b.log.len() as u64
        };
        let _ = self.live.send(seq);
        seq
    }

    /// The commands of each channel, in the order the channels opened.
    pub fn commands(&self) -> Vec<Vec<Value>> {
        let b = self.book.lock().unwrap();
        let mut order: Vec<u32> = Vec::new();
        let mut by: HashMap<u32, Vec<Value>> = HashMap::new();
        for (ch, v) in &b.commands {
            if !order.contains(ch) {
                order.push(*ch);
            }
            by.entry(*ch).or_default().push(v.clone());
        }
        order
            .into_iter()
            .map(|ch| by.remove(&ch).unwrap())
            .collect()
    }

    /// Channels the relay or the device closed.
    pub fn closed(&self) -> usize {
        self.book.lock().unwrap().closed.len()
    }
}

async fn frame(ws: &mut Ws) -> RelayFrame {
    loop {
        match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => return RelayFrame::decode(&b).unwrap(),
            _ => continue,
        }
    }
}

async fn serve(
    mut ws: Ws,
    keys: KeyPair,
    api: u32,
    book: Arc<Mutex<Book>>,
    mut live: broadcast::Receiver<u64>,
) {
    let mut chans: HashMap<u32, Chan> = HashMap::new();
    loop {
        let out = tokio::select! {
            f = frame(&mut ws) => on_frame(f, &keys, api, &book, &mut chans),
            Ok(seq) = live.recv() => on_live(seq, &book, &mut chans),
        };
        for f in out {
            ws.send(Message::Binary(f.encode().into())).await.unwrap();
        }
    }
}

fn on_frame(
    f: RelayFrame,
    keys: &KeyPair,
    api: u32,
    book: &Mutex<Book>,
    chans: &mut HashMap<u32, Chan>,
) -> Vec<RelayFrame> {
    match f {
        RelayFrame::Open { ch } => {
            chans.insert(ch, Chan::default());
            vec![]
        }
        RelayFrame::Close { ch } => {
            chans.remove(&ch);
            book.lock().unwrap().closed.push(ch);
            vec![]
        }
        RelayFrame::Data { ch, bytes } => {
            let Some(chan) = chans.get_mut(&ch) else {
                return vec![];
            };
            let Some(session) = chan.session.as_mut() else {
                let (&kind, msg1) = bytes.split_first().unwrap();
                let mut hs = noise::responder(noise::pattern_of(kind).unwrap(), keys).unwrap();
                let _: Hello1 = noise::read(&mut hs, msg1).unwrap();
                let msg2 = noise::write(&mut hs, &Hello2 { api }).unwrap();
                chan.session = Some(Session::new(hs.into_transport_mode().unwrap()));
                return vec![RelayFrame::Data { ch, bytes: msg2 }];
            };
            let Some(msg) = device_msg(api, session, &bytes) else {
                // Strict: an unknown message ends the channel.
                chans.remove(&ch);
                book.lock().unwrap().closed.push(ch);
                return vec![RelayFrame::Close { ch }];
            };
            book.lock().unwrap().commands.push((ch, msg.clone()));
            answer(ch, chan, api, book, &msg)
        }
        _ => vec![],
    }
}

fn answer(ch: u32, chan: &mut Chan, api: u32, book: &Mutex<Book>, msg: &Value) -> Vec<RelayFrame> {
    let session = chan.session.as_mut().unwrap();
    let mut replies: Vec<Value> = Vec::new();
    match msg["t"].as_str().unwrap() {
        "hello" => {
            replies.push(json!({"t": "welcome", "api": api, "device": "peer", "name": "peer"}))
        }
        "request" => replies
            .push(json!({"t": "response", "id": msg["id"], "status": 200, "body": msg["path"]})),
        t @ ("subscribe" | "resubscribe") => {
            if t == "resubscribe" {
                // A frame of the old stream still on its way, then the marker.
                if let Some(last) = chan.stream {
                    replies.push(json!({"t": "event", "seq": last, "data": "old stream"}));
                }
                replies.push(json!({"t": "subscribed", "id": msg["id"]}));
            }
            let after = msg["after"].as_u64().unwrap();
            let log = book.lock().unwrap().log.clone();
            let mut last = after;
            for (i, data) in log.iter().enumerate().skip(after as usize) {
                last = i as u64 + 1;
                replies.push(json!({"t": "event", "seq": last, "data": data}));
            }
            chan.stream = Some(last);
        }
        _ => {}
    }
    seal(ch, session, &replies)
}

fn on_live(seq: u64, book: &Mutex<Book>, chans: &mut HashMap<u32, Chan>) -> Vec<RelayFrame> {
    let data = book.lock().unwrap().log[seq as usize - 1].clone();
    let mut out = Vec::new();
    for (ch, chan) in chans.iter_mut() {
        if let (Some(last), Some(session)) = (chan.stream, chan.session.as_mut())
            && seq > last
        {
            chan.stream = Some(seq);
            out.extend(seal(
                *ch,
                session,
                &[json!({"t": "event", "seq": seq, "data": data})],
            ));
        }
    }
    out
}

fn seal(ch: u32, session: &mut Session, msgs: &[Value]) -> Vec<RelayFrame> {
    msgs.iter()
        .flat_map(|m| session.seal(m).unwrap())
        .map(|bytes| RelayFrame::Data { ch, bytes })
        .collect()
}

// ---------------------------------------------------------------------------
// The device peer.

/// A device of a fixed API version on one session.
pub struct DevicePeer {
    ws: Ws,
    session: Session,
    pub api: u32,
}

impl DevicePeer {
    /// Opens a session as a paired device and says `Hello` with `api`.
    pub async fn connect(relay: &str, daemon: &[u8; 32], key: &KeyPair, api: u32) -> DevicePeer {
        let hs = noise::initiator(noise::SESSION, key, daemon, None).unwrap();
        Self::open(relay, daemon, hs, noise::KIND_SESSION, &Hello1::now(), api).await
    }

    /// Pairs with the daemon of `code` and stays on that session.
    pub async fn pair(code: &str, key: &KeyPair, api: u32) -> DevicePeer {
        let code = PairingCode::parse(PREFIX, code).unwrap();
        let mut hello = Hello1::now();
        hello.offer = Some(code.offer_id());
        hello.name = Some(format!("v{api}"));
        hello.kind = Some("phone".into());
        let hs = noise::initiator(noise::PAIR, key, &code.daemon, Some(&code.secret)).unwrap();
        Self::open(&code.relay, &code.daemon, hs, noise::KIND_PAIR, &hello, api).await
    }

    async fn open(
        relay: &str,
        daemon: &[u8; 32],
        mut hs: snow::HandshakeState,
        kind: u8,
        hello: &Hello1,
        api: u32,
    ) -> DevicePeer {
        let id = blindrelay::keys::daemon_id(daemon);
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("{relay}/v1/device/{id}"))
            .await
            .unwrap();
        let mut first = vec![kind];
        first.extend(noise::write(&mut hs, hello).unwrap());
        ws.send(Message::Binary(first.into())).await.unwrap();
        let msg2 = binary(&mut ws).await.unwrap();
        let _: Hello2 = noise::read(&mut hs, &msg2).unwrap();
        let session = Session::new(hs.into_transport_mode().unwrap());
        let mut peer = DevicePeer { ws, session, api };
        peer.send(&json!({"t": "hello", "api": api})).await;
        peer
    }

    pub async fn send(&mut self, msg: &Value) {
        for w in self.session.seal(msg).unwrap() {
            self.ws.send(Message::Binary(w.into())).await.unwrap();
        }
    }

    /// The next daemon message as this version reads it: `Err` with the raw
    /// text when it does not know it, `None` when the channel closed.
    pub async fn next(&mut self) -> Option<Result<Value, String>> {
        loop {
            let wire = binary(&mut self.ws).await?;
            let msg = if self.api == 1 {
                let raw = match self.session.open::<Value>(&wire) {
                    Ok(Some(raw)) => raw,
                    Ok(None) => continue,
                    Err(e) => return Some(Err(e.to_string())),
                };
                match serde_json::from_value::<V1Daemon>(raw.clone()) {
                    Ok(m) => Ok(serde_json::to_value(m).unwrap()),
                    Err(_) => Err(raw.to_string()),
                }
            } else {
                match self.session.open::<DaemonMsg>(&wire) {
                    Ok(Some(m)) => Ok(serde_json::to_value(m).unwrap()),
                    Ok(None) => continue,
                    Err(e) => Err(e.to_string()),
                }
            };
            return Some(msg);
        }
    }
}

async fn binary(ws: &mut Ws) -> Option<Vec<u8>> {
    loop {
        match ws.next().await? {
            Ok(Message::Binary(b)) => return Some(b.to_vec()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        }
    }
}
