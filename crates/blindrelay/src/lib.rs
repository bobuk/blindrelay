//! An end-to-end encrypted relay between a program on a computer and its pages on a phone or in
//! a browser.
//!
//! The program (the *daemon* here) keeps one outgoing WebSocket to the relay, so it opens no
//! port. A *device* opens a WebSocket to the relay and is routed to a daemon by its id.
//! Everything between them is encrypted with Noise IK (pairing: IKpsk2 with a one-time secret
//! from a QR code), so the relay only forwards bytes it cannot read. One relay serves any number
//! of products: each has its own keys and its own prefix of the pairing code.
//!
//! - [`daemon`]: the program's side: [`daemon::spawn`], the [`daemon::Handler`] it
//!   implements, and [`devices::DeviceStore`].
//! - [`device`]: the device's side in Rust: [`device::pair`] and [`device::connect`]. The browser
//!   has the npm package of this repository.
//! - [`pairing`]: the pairing code (the text of the QR code).
//! - `bridge` (feature `bridge`): ordinary HTTP pages of the program over the same calls.
//! - `server` (feature `server`): the relay itself: routing, registration, limits.
//! - `push` (feature `push`): Web Push sent by the daemon.
//!
//! `docs/protocol.md` has the bytes.

#[cfg(feature = "bridge")]
pub mod bridge;
mod channel;
pub mod daemon;
pub mod device;
pub mod devices;
pub mod envelope;
pub mod frame;
pub mod keys;
pub mod noise;
pub mod pairing;
pub mod proof;
#[cfg(feature = "push")]
pub mod push;
mod replay;
#[cfg(feature = "server")]
pub mod server;
pub mod session;
mod socket;

pub use socket::Keepalive;

/// The version of the device ↔ daemon protocol. A device and a daemon tell
/// each other theirs in `Hello`/`Welcome`; with another version only the
/// common commands work. Version 2 adds `Resubscribe` and
/// `Subscribed`; both peers must speak 2 to use them.
pub const API_VERSION: u32 = 2;

/// The common version of two peers: the lower one.
pub fn common_api(device: u32, daemon: u32) -> u32 {
    device.min(daemon)
}

/// The largest frame the relay forwards (a Noise message is at most 65535).
pub const MAX_FRAME: usize = 65_536;

/// The largest message of a session: the whole JSON text, with the envelope and any base64 in it.
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// An error of the relay protocol.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("noise: {0}")]
    Noise(#[from] snow::Error),
    #[cfg(feature = "server")]
    #[error("websocket: {0}")]
    ServerWs(#[from] axum::Error),
    #[error("websocket: {0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("bad frame: {0}")]
    Frame(&'static str),
    #[error("bad pairing code: {0}")]
    Code(&'static str),
    #[error("refused: {0}")]
    Refused(String),
    #[error("the connection closed")]
    Closed,
    #[error("the message is larger than 16 MiB")]
    TooLarge,
    #[error("timed out")]
    Timeout,
    #[cfg(feature = "push")]
    #[error("push: {0}")]
    Push(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The relay URL for a relay host from a config: a bare host means `wss://<host>`; a value with a scheme is taken as it is.
pub fn relay_url(host: &str) -> String {
    if host.contains("://") {
        host.trim_end_matches('/').to_string()
    } else {
        format!("wss://{}", host.trim_end_matches('/'))
    }
}

/// Seconds since the Unix epoch.
pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The path the library answers by itself, with no call to the [`daemon::Handler`]: a page asks
/// it to learn whether the way to the daemon still works.
pub const PING_PATH: &str = "/.blindrelay/ping";

/// The path of a call that carries one HTTP request, see `docs/protocol.md`. The library does not
/// answer it by itself: a program that wants it wraps its handler in `bridge::Bridge`.
pub const HTTP_PATH: &str = "/.blindrelay/http";

/// Random bytes from the OS.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).expect("the OS random source works");
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bare_host_becomes_wss_and_a_url_stays() {
        assert_eq!(super::relay_url("relay.example"), "wss://relay.example");
        assert_eq!(super::relay_url("ws://127.0.0.1:9/"), "ws://127.0.0.1:9");
    }
}
