//! The task behind one device session: it writes commands, reads the daemon's
//! frames, hands replies to their callers by id and events to the stream.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use super::{Command, Pending};
use crate::envelope::{ApiEvent, ApiResponse, DaemonMsg, DeviceMsg};
use crate::session::{GROUP, PAUSE, Session};
use crate::socket::Client as Ws;
use crate::{Error, Result};

pub(super) struct Pump {
    pub ws: Ws,
    pub session: Session,
    pub commands: mpsc::Receiver<Command>,
    pub pending: Pending,
    pub ended: Arc<AtomicBool>,
    pub revoked: Arc<AtomicBool>,
    /// The common API version of the session.
    pub api: u32,
}

/// The stream state of a session.
#[derive(Default)]
struct Stream {
    events: Option<mpsc::Sender<ApiEvent>>,
    /// Streams asked for so far: the id of the latest `Resubscribe`.
    count: u64,
    /// A `Resubscribe` whose `Subscribed` has not come yet: events before it are old.
    awaiting: Option<u64>,
    /// The session exists for this one stream only.
    dedicated: bool,
}

pub(super) async fn run(mut p: Pump) {
    let mut stream = Stream::default();
    loop {
        tokio::select! {
            wire = recv(&mut p.ws) => {
                let Ok(wire) = wire else { break };
                match p.session.open::<DaemonMsg>(&wire) {
                    Ok(Some(DaemonMsg::Response { id, status, body })) => {
                        // A reply whose call timed out finds no waiter and is dropped.
                        let waiter = p.pending.lock().expect("pending").remove(&id);
                        if let Some(tx) = waiter { let _ = tx.send(ApiResponse { status, body }); }
                    }
                    Ok(Some(DaemonMsg::Subscribed { id })) if p.api >= 2 => {
                        if stream.awaiting == Some(id) { stream.awaiting = None; }
                    }
                    Ok(Some(DaemonMsg::Event { seq, data })) => {
                        if stream.awaiting.is_some() { continue; }
                        if let Some(tx) = &stream.events && tx.try_send(ApiEvent { seq, data }).is_err() {
                            // End the stream at its last contiguous event, without holding
                            // replies or Pong; the reader resumes from there.
                            if stream.dedicated { break; }
                            stream.events = None;
                        }
                    }
                    Ok(Some(DaemonMsg::Revoked)) => { p.revoked.store(true, Ordering::Release); break }
                    Ok(Some(DaemonMsg::Refused { .. } | DaemonMsg::Subscribed { .. })) | Err(_) => break,
                    Ok(Some(DaemonMsg::Welcome { .. })) | Ok(None) => {}
                }
            }
            _ = closed(&stream.events), if stream.dedicated => break,
            cmd = p.commands.recv(), if !stream.dedicated => {
                let Some(cmd) = cmd else { break };
                let msg = match cmd {
                    Command::Request(msg) => msg,
                    Command::Dedicated(after, tx) => {
                        stream.dedicated = true;
                        stream.events = Some(tx);
                        DeviceMsg::Subscribe { after }
                    }
                    Command::Subscribe(after, tx) => {
                        stream.events = Some(tx);
                        stream.count += 1;
                        if stream.count == 1 || p.api < 2 {
                            DeviceMsg::Subscribe { after }
                        } else {
                            stream.awaiting = Some(stream.count);
                            DeviceMsg::Resubscribe { after, id: stream.count }
                        }
                    }
                };
                if send(&mut p.ws, &mut p.session, &msg).await.is_err() { break }
            }
        }
    }
    // New calls fail at once; calls in flight fail with `Closed`.
    p.commands.close();
    p.ended.store(true, Ordering::Release);
    p.pending.lock().expect("pending").clear();
    let _ = p.ws.send(Message::Close(None)).await;
}

async fn closed(events: &Option<mpsc::Sender<ApiEvent>>) {
    match events {
        Some(tx) => tx.closed().await,
        None => std::future::pending().await,
    }
}

pub(super) async fn send(ws: &mut Ws, session: &mut Session, msg: &DeviceMsg) -> Result<()> {
    for (i, wire) in session.seal(msg)?.into_iter().enumerate() {
        if i > 0 && i % GROUP == 0 {
            tokio::time::sleep(PAUSE).await;
        }
        ws.send(Message::Binary(wire.into())).await?;
    }
    Ok(())
}

pub(super) async fn recv(ws: &mut Ws) -> Result<Vec<u8>> {
    loop {
        match ws.recv().await? {
            Message::Binary(b) => return Ok(b.to_vec()),
            Message::Close(_) => return Err(Error::Closed),
            _ => continue,
        }
    }
}
