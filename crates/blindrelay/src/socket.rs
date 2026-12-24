//! WebSocket deadlines for both clients and both server routes: a Ping when
//! the link is quiet, and an end when nothing comes from the peer for too long.

use crate::{Error, Result};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

/// The deadline of a WebSocket connect, of a handshake and of one send.
pub(crate) const CONNECT: Duration = Duration::from_secs(10);

/// When a socket sends Ping and when it gives up on a silent peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keepalive {
    /// A Ping goes out this often.
    pub ping: Duration,
    /// The socket ends when nothing (not even a Pong) came for this long.
    pub idle: Duration,
}

impl Default for Keepalive {
    fn default() -> Self {
        Keepalive {
            ping: Duration::from_secs(15),
            idle: Duration::from_secs(45),
        }
    }
}

pub(crate) type Client = Socket<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>, Message>;
#[cfg(feature = "server")]
pub(crate) type Server = Socket<axum::extract::ws::WebSocket, axum::extract::ws::Message>;

pub(crate) async fn connect(url: String, keepalive: Keepalive) -> Result<Client> {
    let (ws, _) = timeout(CONNECT, tokio_tungstenite::connect_async(url))
        .await
        .map_err(|_| Error::Timeout)??;
    Ok(Socket::new(
        ws,
        || Message::Ping(Default::default()),
        keepalive,
    ))
}

pub(crate) struct Socket<S, M> {
    ws: S,
    ping: fn() -> M,
    keepalive: Keepalive,
    next_ping: Instant,
    deadline: Instant,
}

impl<S, M, E> Socket<S, M>
where
    S: Stream<Item = std::result::Result<M, E>> + Sink<M, Error = E> + Unpin,
    Error: From<E>,
{
    pub(crate) fn new(ws: S, ping: fn() -> M, keepalive: Keepalive) -> Self {
        let now = Instant::now();
        Self {
            ws,
            ping,
            keepalive,
            next_ping: now + keepalive.ping,
            deadline: now + keepalive.idle,
        }
    }

    pub(crate) async fn send(&mut self, msg: M) -> Result<()> {
        timeout(CONNECT, self.ws.send(msg))
            .await
            .map_err(|_| Error::Timeout)??;
        Ok(())
    }

    // select! may cancel recv on each outgoing frame. Keep the timers on
    // the socket. Only incoming traffic (including Pong) extends the deadline.
    // Tungstenite queues Pong on Ping and flushes it on the next read or write.
    pub(crate) async fn recv(&mut self) -> Result<M> {
        loop {
            let now = Instant::now();
            if now >= self.deadline {
                return Err(Error::Timeout);
            }
            if now >= self.next_ping {
                self.send((self.ping)()).await?;
                self.next_ping = Instant::now() + self.keepalive.ping;
                continue;
            }
            tokio::select! {
                _ = sleep_until(self.next_ping.min(self.deadline)) => continue,
                msg = self.ws.next() => {
                    let msg = msg.ok_or(Error::Closed)??;
                    self.deadline = Instant::now() + self.keepalive.idle;
                    return Ok(msg);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
