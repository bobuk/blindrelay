//! Frames between the relay and a daemon (binary WebSocket messages).
//! A device talks to the relay with raw binary messages: each one is a
//! Noise message (the first one carries a kind byte, see [`crate::noise`]).

use crate::{Error, Result};

/// One frame on the daemon's connection to the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayFrame {
    /// relay → daemon: prove you own the key (see [`crate::proof`]).
    Challenge { eph: [u8; 32], nonce: [u8; 32] },
    /// daemon → relay: the daemon key and the proof.
    Register { key: [u8; 32], mac: [u8; 32] },
    /// relay → daemon: registered under this id.
    Registered { id: String },
    /// relay → daemon: a device connected on this channel.
    Open { ch: u32 },
    /// both ways: bytes of a channel.
    Data { ch: u32, bytes: Vec<u8> },
    /// both ways: the channel closed.
    Close { ch: u32 },
}

const CHALLENGE: u8 = 1;
const REGISTER: u8 = 2;
const REGISTERED: u8 = 3;
const OPEN: u8 = 4;
const DATA: u8 = 5;
const CLOSE: u8 = 6;

impl RelayFrame {
    /// The bytes of the frame.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            RelayFrame::Challenge { eph, nonce } => {
                out.push(CHALLENGE);
                out.extend_from_slice(eph);
                out.extend_from_slice(nonce);
            }
            RelayFrame::Register { key, mac } => {
                out.push(REGISTER);
                out.extend_from_slice(key);
                out.extend_from_slice(mac);
            }
            RelayFrame::Registered { id } => {
                out.push(REGISTERED);
                out.extend_from_slice(id.as_bytes());
            }
            RelayFrame::Open { ch } => channel(&mut out, OPEN, *ch),
            RelayFrame::Close { ch } => channel(&mut out, CLOSE, *ch),
            RelayFrame::Data { ch, bytes } => {
                channel(&mut out, DATA, *ch);
                out.extend_from_slice(bytes);
            }
        }
        out
    }

    /// The frame of some bytes.
    pub fn decode(bytes: &[u8]) -> Result<RelayFrame> {
        let (&tag, rest) = bytes.split_first().ok_or(Error::Frame("empty"))?;
        match tag {
            CHALLENGE => {
                let (eph, nonce) = pair(rest)?;
                Ok(RelayFrame::Challenge { eph, nonce })
            }
            REGISTER => {
                let (key, mac) = pair(rest)?;
                Ok(RelayFrame::Register { key, mac })
            }
            REGISTERED => Ok(RelayFrame::Registered {
                id: String::from_utf8(rest.to_vec()).map_err(|_| Error::Frame("id"))?,
            }),
            OPEN => Ok(RelayFrame::Open { ch: ch_of(rest)? }),
            CLOSE => Ok(RelayFrame::Close { ch: ch_of(rest)? }),
            DATA => Ok(RelayFrame::Data {
                ch: ch_of(rest)?,
                bytes: rest[4..].to_vec(),
            }),
            _ => Err(Error::Frame("unknown tag")),
        }
    }
}

fn channel(out: &mut Vec<u8>, tag: u8, ch: u32) {
    out.push(tag);
    out.extend_from_slice(&ch.to_be_bytes());
}

fn ch_of(rest: &[u8]) -> Result<u32> {
    let head: [u8; 4] = rest
        .get(..4)
        .and_then(|b| b.try_into().ok())
        .ok_or(Error::Frame("channel"))?;
    Ok(u32::from_be_bytes(head))
}

fn pair(rest: &[u8]) -> Result<([u8; 32], [u8; 32])> {
    if rest.len() != 64 {
        return Err(Error::Frame("length"));
    }
    let a = rest[..32].try_into().map_err(|_| Error::Frame("length"))?;
    let b = rest[32..].try_into().map_err(|_| Error::Frame("length"))?;
    Ok((a, b))
}

#[cfg(test)]
mod tests {
    use super::RelayFrame;

    #[test]
    fn every_frame_round_trips() {
        let frames = [
            RelayFrame::Challenge {
                eph: [1; 32],
                nonce: [2; 32],
            },
            RelayFrame::Register {
                key: [3; 32],
                mac: [4; 32],
            },
            RelayFrame::Registered { id: "ab12".into() },
            RelayFrame::Open { ch: 7 },
            RelayFrame::Data {
                ch: 7,
                bytes: vec![9, 9, 9],
            },
            RelayFrame::Close { ch: u32::MAX },
        ];
        for frame in frames {
            assert_eq!(RelayFrame::decode(&frame.encode()).unwrap(), frame);
        }
    }

    #[test]
    fn short_or_unknown_bytes_are_refused() {
        assert!(RelayFrame::decode(&[]).is_err());
        assert!(RelayFrame::decode(&[5, 0]).is_err());
        assert!(RelayFrame::decode(&[99]).is_err());
        assert!(RelayFrame::decode(&[1, 0, 0]).is_err());
    }
}
