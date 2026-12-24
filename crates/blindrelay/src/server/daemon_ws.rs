//! A daemon's connection: the ownership proof, then frames both ways.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tokio::sync::mpsc;

use super::{DaemonLink, Relay};
use crate::frame::RelayFrame;
use crate::proof::Challenge;
use crate::socket::{CONNECT, Keepalive, Server};

pub(super) async fn upgrade(ws: WebSocketUpgrade, State(relay): State<Arc<Relay>>) -> Response {
    let max = relay.limits.limits.max_frame + 16;
    ws.max_message_size(max)
        .on_upgrade(move |socket| async move {
            if let Err(e) = run(socket, relay).await {
                tracing::debug!("daemon link ended: {e}");
            }
        })
}

async fn authenticate(socket: &mut Server) -> Result<String, String> {
    let challenge = Challenge::new();
    let ask = RelayFrame::Challenge {
        eph: challenge.eph,
        nonce: challenge.nonce,
    };
    send(socket, &ask).await?;
    let RelayFrame::Register { key, mac } = recv(socket).await? else {
        return Err("expected register".into());
    };
    if !challenge.verify(&key, &mac) {
        return Err("bad proof".into());
    }
    Ok(crate::keys::daemon_id(&key))
}

async fn run(socket: WebSocket, relay: Arc<Relay>) -> Result<(), String> {
    let mut socket = Server::new(
        socket,
        || Message::Ping(Default::default()),
        Keepalive::default(),
    );
    let id = tokio::time::timeout(CONNECT, authenticate(&mut socket))
        .await
        .map_err(|_| "registration timed out")??;
    let generation = relay.next_generation.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel::<RelayFrame>(256);
    {
        let mut daemons = relay.daemons.lock().expect("relay lock");
        if daemons.len() >= relay.limits.limits.max_daemons && !daemons.contains_key(&id) {
            return Err("the relay is full".into());
        }
        // A reconnect replaces the old link; its device channels end.
        daemons.insert(
            id.clone(),
            DaemonLink {
                generation,
                to_daemon: tx,
                devices: Default::default(),
            },
        );
    }
    let result = async {
        send(&mut socket, &RelayFrame::Registered { id: id.clone() }).await?;

        loop {
            tokio::select! {
                frame = recv(&mut socket) => match frame {
                    Ok(RelayFrame::Data { ch, bytes }) => to_device(&relay, &id, ch, bytes),
                    Ok(RelayFrame::Close { ch }) => close_device(&relay, &id, ch),
                    Ok(_) => break Err("unexpected frame".to_string()),
                    Err(e) => break Err(e),
                },
                frame = rx.recv() => match frame {
                    Some(frame) => {
                        if let Err(e) = send(&mut socket, &frame).await { break Err(e) }
                    }
                    None => break Ok(()),
                },
            }
        }
    }
    .await;
    let mut daemons = relay.daemons.lock().expect("relay lock");
    if daemons.get(&id).is_some_and(|l| l.generation == generation) {
        daemons.remove(&id);
    }
    result
}

fn to_device(relay: &Relay, id: &str, ch: u32, bytes: Vec<u8>) {
    let mut daemons = relay.daemons.lock().expect("relay lock");
    if let Some(link) = daemons.get_mut(id)
        && let Some(tx) = link.devices.get(&ch)
        && tx.try_send(bytes).is_err()
    {
        // A device that does not read is cut off.
        link.devices.remove(&ch);
    }
}

fn close_device(relay: &Relay, id: &str, ch: u32) {
    let mut daemons = relay.daemons.lock().expect("relay lock");
    if let Some(link) = daemons.get_mut(id) {
        link.devices.remove(&ch);
    }
}

async fn send(socket: &mut Server, frame: &RelayFrame) -> Result<(), String> {
    socket
        .send(Message::Binary(frame.encode().into()))
        .await
        .map_err(|e| e.to_string())
}

async fn recv(socket: &mut Server) -> Result<RelayFrame, String> {
    loop {
        match socket.recv().await {
            Ok(Message::Binary(b)) => {
                return RelayFrame::decode(&b).map_err(|e| e.to_string());
            }
            Ok(Message::Close(_)) => return Err("closed".into()),
            Ok(_) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}
