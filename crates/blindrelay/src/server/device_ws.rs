//! A device's connection: routed to its daemon on a fresh channel number.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::sync::mpsc;

use super::Relay;
use crate::frame::RelayFrame;
use crate::socket::{CONNECT, Keepalive, Server};

pub(super) async fn upgrade(
    ws: WebSocketUpgrade,
    Path(daemon): Path<String>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(relay): State<Arc<Relay>>,
) -> Response {
    if !relay
        .limits
        .connect_ok(relay.limits.client(peer.ip(), &headers))
    {
        return (StatusCode::TOO_MANY_REQUESTS, "too many connections").into_response();
    }
    let Some((ch, to_daemon, from_daemon)) = open(&relay, &daemon) else {
        return (StatusCode::NOT_FOUND, "no such daemon, or it is full").into_response();
    };
    let max = relay.limits.limits.max_frame;
    ws.max_message_size(max)
        .on_upgrade(move |socket| async move {
            pump(socket, &relay, ch, &to_daemon, from_daemon).await;
            let _ = tokio::time::timeout(CONNECT, to_daemon.send(RelayFrame::Close { ch })).await;
            let mut daemons = relay.daemons.lock().expect("relay lock");
            if let Some(link) = daemons.get_mut(&daemon) {
                link.devices.remove(&ch);
            }
        })
}

type Opened = (u32, mpsc::Sender<RelayFrame>, mpsc::Receiver<Vec<u8>>);

/// Takes a channel number on the daemon's link and tells the daemon.
fn open(relay: &Relay, daemon: &str) -> Option<Opened> {
    let mut daemons = relay.daemons.lock().expect("relay lock");
    let link = daemons.get_mut(daemon)?;
    if link.devices.len() >= relay.limits.limits.channels_per_daemon {
        return None;
    }
    let ch = relay.next_channel.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel(256);
    link.to_daemon.try_send(RelayFrame::Open { ch }).ok()?;
    link.devices.insert(ch, tx);
    Some((ch, link.to_daemon.clone(), rx))
}

async fn pump(
    socket: WebSocket,
    relay: &Relay,
    ch: u32,
    to_daemon: &mpsc::Sender<RelayFrame>,
    mut from_daemon: mpsc::Receiver<Vec<u8>>,
) {
    let mut socket = Server::new(
        socket,
        || Message::Ping(Default::default()),
        Keepalive::default(),
    );
    let limiter = relay.limits.channel();
    loop {
        tokio::select! {
            msg = socket.recv() => match msg {
                Ok(Message::Binary(bytes)) => {
                    if limiter.check().is_err() {
                        tracing::debug!(ch, "device over its message rate");
                        return;
                    }
                    let frame = RelayFrame::Data { ch, bytes: bytes.to_vec() };
                    if to_daemon.try_send(frame).is_err() { return }
                }
                Ok(Message::Close(_)) | Err(_) => return,
                Ok(_) => {}
            },
            bytes = from_daemon.recv() => match bytes {
                Some(bytes) => {
                    if socket.send(Message::Binary(bytes.into())).await.is_err() { return }
                }
                None => {
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
            },
        }
    }
}
