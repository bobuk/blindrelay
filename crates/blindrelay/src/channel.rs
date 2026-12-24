//! One device channel on the daemon side: the responder handshake, then
//! requests, responses and the event stream over the encrypted session.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc};

use crate::daemon::Handler;
use crate::devices::{DeviceInfo, DeviceStore, NewDevice};
use crate::envelope::{ApiEvent, ApiRequest, DaemonMsg, DeviceMsg};
use crate::frame::RelayFrame;
use crate::keys::KeyPair;
use crate::noise::{self, Hello1, Hello2};
use crate::replay::ReplayCache;
use crate::session::Session;
use crate::{Error, Result};

/// What every channel of one daemon shares.
pub(crate) struct Shared {
    pub keys: KeyPair,
    pub name: String,
    pub handler: Arc<dyn Handler>,
    pub devices: Arc<dyn DeviceStore>,
    pub replay: ReplayCache,
    pub revoked: broadcast::Sender<String>,
}

const HANDSHAKE: Duration = Duration::from_secs(10);

/// Serves one channel until the device or the relay closes it.
pub(crate) async fn run(
    ch: u32,
    shared: Arc<Shared>,
    mut inbox: mpsc::Receiver<Vec<u8>>,
    out: mpsc::Sender<RelayFrame>,
) {
    let mut revoked = shared.revoked.subscribe();
    let result = match handshake(ch, &shared, &mut inbox, &out).await {
        Ok((session, pairing)) => {
            serve(ch, &shared, session, pairing, inbox, &out, &mut revoked).await
        }
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        tracing::debug!(ch, "relay channel ended: {e}");
    }
    let _ = out.send(RelayFrame::Close { ch }).await;
}

/// The longest name and kind of a device, in characters.
const LABEL: usize = 64;

fn label(given: Option<String>, missing: &str) -> String {
    let given = given.unwrap_or_default();
    let clean = given.chars().filter(|c| !c.is_control()).take(LABEL);
    let clean = clean.collect::<String>().trim().to_string();
    if clean.is_empty() {
        missing.into()
    } else {
        clean
    }
}

async fn handshake(
    ch: u32,
    shared: &Shared,
    inbox: &mut mpsc::Receiver<Vec<u8>>,
    out: &mpsc::Sender<RelayFrame>,
) -> Result<(Session, Option<NewDevice>)> {
    let first = tokio::time::timeout(HANDSHAKE, inbox.recv())
        .await
        .map_err(|_| Error::Timeout)?
        .ok_or(Error::Closed)?;
    let (&kind, msg1) = first.split_first().ok_or(Error::Frame("empty hello"))?;
    let mut hs = noise::responder(noise::pattern_of(kind)?, &shared.keys)?;
    let hello: Hello1 = noise::read(&mut hs, msg1)?;
    let now = crate::now_secs();
    if !hello.is_fresh(now) || !shared.replay.first_time(&hello.nonce, now) {
        return Err(Error::Refused("stale or replayed hello".into()));
    }
    let key = hs
        .get_remote_static()
        .and_then(crate::keys::to32)
        .ok_or(Error::Frame("no device key"))?;
    let pairing = if kind == noise::KIND_PAIR {
        let offer = hello
            .offer
            .as_deref()
            .ok_or(Error::Refused("no offer".into()))?;
        let secret = shared
            .devices
            .take_offer(offer, now)
            .ok_or(Error::Refused("unknown or used offer".into()))?;
        hs.set_psk(noise::PSK_SLOT, &secret)?;
        Some(NewDevice {
            key,
            offer: offer.to_string(),
            name: label(hello.name, "device"),
            kind: label(hello.kind, "phone"),
        })
    } else {
        if shared.devices.active(&key).is_none() {
            return Err(Error::Refused("unknown or revoked device".into()));
        }
        None
    };
    let msg2 = noise::write(
        &mut hs,
        &Hello2 {
            api: crate::API_VERSION,
        },
    )?;
    send(out, ch, msg2).await?;
    Ok((Session::new(hs.into_transport_mode()?), pairing))
}

#[allow(clippy::too_many_arguments)]
async fn serve(
    ch: u32,
    shared: &Shared,
    mut session: Session,
    mut pairing: Option<NewDevice>,
    mut inbox: mpsc::Receiver<Vec<u8>>,
    out: &mpsc::Sender<RelayFrame>,
    revoked: &mut broadcast::Receiver<String>,
) -> Result<()> {
    let key = session.remote().ok_or(Error::Frame("no device key"))?;
    let mut device: Option<DeviceInfo> = None;
    let (reply_tx, mut replies) = mpsc::channel::<DaemonMsg>(64);
    let mut events: Option<broadcast::Receiver<ApiEvent>> = None;
    let mut last_seq = 0u64;
    // The common API version, known once the device said `Hello`.
    let mut api = 0u32;
    loop {
        tokio::select! {
            wire = inbox.recv() => {
                let Some(wire) = wire else { return Ok(()) };
                let msg = match session.open::<DeviceMsg>(&wire) {
                    Ok(Some(msg)) => msg,
                    Ok(None) => continue,
                    Err(e @ Error::TooLarge) => {
                        seal(&mut session, out, ch, &DaemonMsg::Refused { reason: e.to_string() }).await?;
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                };
                match msg {
                    DeviceMsg::Hello { api: theirs } => {
                        api = crate::common_api(theirs, crate::API_VERSION);
                        let info = match pairing.take() {
                            Some(new) => shared.devices.add(new),
                            None => shared.devices.active(&key).ok_or(Error::Refused("revoked".into()))?,
                        };
                        let welcome = DaemonMsg::Welcome { api: crate::API_VERSION, device: info.id.clone(), name: shared.name.clone() };
                        device = Some(info);
                        seal(&mut session, out, ch, &welcome).await?;
                    }
                    DeviceMsg::Request { id, method, path, body } => {
                        let Some(info) = device.clone() else { return Err(Error::Refused("no hello".into())) };
                        if path == crate::PING_PATH {
                            let pong = DaemonMsg::Response { id, status: 204, body: serde_json::Value::Null };
                            seal(&mut session, out, ch, &pong).await?;
                            continue;
                        }
                        let handler = shared.handler.clone();
                        let tx = reply_tx.clone();
                        tokio::spawn(async move {
                            let r = handler.request(info, ApiRequest { method, path, body }).await;
                            let _ = tx.send(DaemonMsg::Response { id, status: r.status, body: r.body }).await;
                        });
                    }
                    DeviceMsg::Subscribe { after } | DeviceMsg::Resubscribe { after, .. } => {
                        if device.is_none() { return Err(Error::Refused("no hello".into())) }
                        if let DeviceMsg::Resubscribe { id, .. } = msg {
                            if api < 2 {
                                // A v1 peer never sends this; a strict v1 daemon would end here too.
                                let reason = "resubscribe needs API 2".to_string();
                                seal(&mut session, out, ch, &DaemonMsg::Refused { reason: reason.clone() }).await?;
                                return Err(Error::Refused(reason));
                            }
                            // Every frame of the old stream went out before this marker.
                            seal(&mut session, out, ch, &DaemonMsg::Subscribed { id }).await?;
                        }
                        let rx = shared.handler.subscribe();
                        last_seq = after;
                        for e in shared.handler.events_since(after) {
                            last_seq = last_seq.max(e.seq);
                            seal(&mut session, out, ch, &DaemonMsg::Event { seq: e.seq, data: e.data }).await?;
                        }
                        events = Some(rx);
                    }
                }
            }
            Some(reply) = replies.recv() => seal(&mut session, out, ch, &reply).await?,
            event = next_event(&mut events) => match event {
                Ok(e) if e.seq > last_seq => {
                    last_seq = e.seq;
                    seal(&mut session, out, ch, &DaemonMsg::Event { seq: e.seq, data: e.data }).await?;
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    for e in shared.handler.events_since(last_seq) {
                        last_seq = last_seq.max(e.seq);
                        seal(&mut session, out, ch, &DaemonMsg::Event { seq: e.seq, data: e.data }).await?;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => events = None,
            },
            id = revoked.recv() => {
                if let (Ok(id), Some(info)) = (id, &device) && id == info.id {
                    seal(&mut session, out, ch, &DaemonMsg::Revoked).await?;
                    return Ok(());
                }
            }
        }
    }
}

async fn next_event(
    events: &mut Option<broadcast::Receiver<ApiEvent>>,
) -> std::result::Result<ApiEvent, broadcast::error::RecvError> {
    match events {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Sends a message. A response over the limit goes out as a 413 with the reason, so its caller
/// hears of it and the session goes on; any other message over the limit ends the session.
async fn seal(
    session: &mut Session,
    out: &mpsc::Sender<RelayFrame>,
    ch: u32,
    msg: &DaemonMsg,
) -> Result<()> {
    let wires = match (session.seal(msg), msg) {
        (Err(Error::TooLarge), DaemonMsg::Response { id, .. }) => {
            session.seal(&DaemonMsg::Response {
                id: *id,
                status: 413,
                body: serde_json::json!({ "rule": "relay.too_large" }),
            })?
        }
        (Err(e @ Error::TooLarge), _) => {
            let reason = e.to_string();
            for wire in session.seal(&DaemonMsg::Refused { reason })? {
                send(out, ch, wire).await?;
            }
            return Err(e);
        }
        (wires, _) => wires?,
    };
    for wire in wires {
        send(out, ch, wire).await?;
    }
    Ok(())
}

async fn send(out: &mpsc::Sender<RelayFrame>, ch: u32, bytes: Vec<u8>) -> Result<()> {
    out.send(RelayFrame::Data { ch, bytes })
        .await
        .map_err(|_| Error::Closed)
}
