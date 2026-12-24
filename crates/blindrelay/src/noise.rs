//! The Noise handshakes between a device (initiator) and a daemon
//! (responder). The device knows the daemon's static key from the pairing
//! code, so both handshakes are IK:
//!
//! - pairing: `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s`, the PSK is the
//!   one-time secret from the code; the daemon looks the secret up by the
//!   offer id in the first message and sets it before it answers;
//! - session: `Noise_IK_25519_ChaChaPoly_BLAKE2s`, the daemon accepts only a
//!   paired, not revoked device key.
//!
//! The first message of a device starts with a kind byte (`P` or `S`). Its
//! payload is a [`Hello1`] with a timestamp and a nonce, so a replayed first
//! message is refused (see `replay.rs`).

use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState};

use crate::keys::KeyPair;
use crate::{Error, Result};

pub const PAIR: &str = "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
pub const SESSION: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
pub const KIND_PAIR: u8 = b'P';
pub const KIND_SESSION: u8 = b'S';
/// The PSK slot of `IKpsk2`.
pub const PSK_SLOT: usize = 2;
/// How far the clock of a device may be from the daemon's, in seconds.
pub const CLOCK_SKEW: u64 = 120;

/// The payload of a device's first handshake message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello1 {
    pub ts: u64,
    pub nonce: String,
    /// Pairing only: the offer the code came with, the device's name and its kind (any word the
    /// product knows, such as `phone`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

impl Hello1 {
    pub fn now() -> Hello1 {
        Hello1 {
            ts: crate::now_secs(),
            nonce: hex::encode(crate::random::<16>()),
            offer: None,
            name: None,
            kind: None,
        }
    }

    /// Whether the timestamp is close enough to now.
    pub fn is_fresh(&self, now: u64) -> bool {
        self.ts.abs_diff(now) <= CLOCK_SKEW
    }
}

/// The payload of the daemon's answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello2 {
    pub api: u32,
}

/// The device side of a handshake.
pub fn initiator(
    pattern: &str,
    device: &KeyPair,
    daemon: &[u8; 32],
    psk: Option<&[u8; 32]>,
) -> Result<HandshakeState> {
    let mut b = Builder::new(pattern.parse()?)
        .local_private_key(&device.private)?
        .remote_public_key(daemon)?;
    if let Some(psk) = psk {
        b = b.psk(PSK_SLOT as u8, psk)?;
    }
    Ok(b.build_initiator()?)
}

/// The daemon side of a handshake.
pub fn responder(pattern: &str, daemon: &KeyPair) -> Result<HandshakeState> {
    Ok(Builder::new(pattern.parse()?)
        .local_private_key(&daemon.private)?
        .build_responder()?)
}

/// The pattern of a kind byte.
pub fn pattern_of(kind: u8) -> Result<&'static str> {
    match kind {
        KIND_PAIR => Ok(PAIR),
        KIND_SESSION => Ok(SESSION),
        _ => Err(Error::Frame("handshake kind")),
    }
}

/// Writes a handshake message with a JSON payload.
pub fn write<T: Serialize>(hs: &mut HandshakeState, payload: &T) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(payload)?;
    let mut buf = vec![0u8; body.len() + 256];
    let n = hs.write_message(&body, &mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

/// Reads a handshake message with a JSON payload.
pub fn read<T: for<'de> Deserialize<'de>>(hs: &mut HandshakeState, msg: &[u8]) -> Result<T> {
    let mut buf = vec![0u8; msg.len()];
    let n = hs.read_message(msg, &mut buf)?;
    Ok(serde_json::from_slice(&buf[..n])?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_handshake_needs_the_same_secret_on_both_sides() {
        let daemon = KeyPair::generate();
        let device = KeyPair::generate();
        for (dev_psk, daemon_psk, ok) in [([7u8; 32], [7u8; 32], true), ([7; 32], [8; 32], false)] {
            let mut i = initiator(PAIR, &device, &daemon.public, Some(&dev_psk)).unwrap();
            let mut r = responder(PAIR, &daemon).unwrap();
            let m1 = write(&mut i, &Hello1::now()).unwrap();
            let _: Hello1 = read(&mut r, &m1).unwrap();
            assert_eq!(r.get_remote_static().unwrap(), device.public);
            r.set_psk(PSK_SLOT, &daemon_psk).unwrap();
            let m2 = write(&mut r, &Hello2 { api: 1 }).unwrap();
            assert_eq!(read::<Hello2>(&mut i, &m2).is_ok(), ok);
        }
    }

    #[test]
    fn a_session_handshake_reaches_transport_mode() {
        let daemon = KeyPair::generate();
        let device = KeyPair::generate();
        let mut i = initiator(SESSION, &device, &daemon.public, None).unwrap();
        let mut r = responder(SESSION, &daemon).unwrap();
        let m1 = write(&mut i, &Hello1::now()).unwrap();
        let _: Hello1 = read(&mut r, &m1).unwrap();
        let m2 = write(&mut r, &Hello2 { api: 1 }).unwrap();
        let _: Hello2 = read(&mut i, &m2).unwrap();
        assert!(i.into_transport_mode().is_ok() && r.into_transport_mode().is_ok());
    }

    #[test]
    fn an_old_hello_is_not_fresh() {
        let mut h = Hello1::now();
        assert!(h.is_fresh(h.ts + 60));
        h.ts -= 1000;
        assert!(!h.is_fresh(crate::now_secs()));
    }
}
