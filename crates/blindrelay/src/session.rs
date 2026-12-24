//! An encrypted session after the handshake. A JSON message is split into
//! chunks that fit one Noise message; each chunk starts with a flag byte
//! (1 = more follows, 0 = last). Noise counts messages, so a replayed,
//! dropped or reordered chunk makes decryption fail and the session ends.

use serde::{Deserialize, Serialize};
use snow::TransportState;

use crate::{Error, Result};

/// The largest plaintext of one Noise message (65535 minus the tag).
const CHUNK: usize = 65_535 - 16 - 1;

/// One side's encrypted session.
pub struct Session {
    transport: TransportState,
    partial: Vec<u8>,
}

impl Session {
    pub fn new(transport: TransportState) -> Session {
        Session {
            transport,
            partial: Vec::new(),
        }
    }

    /// The other side's static key.
    pub fn remote(&self) -> Option<[u8; 32]> {
        self.transport
            .get_remote_static()
            .and_then(crate::keys::to32)
    }

    /// Encrypts a message into one or more wire messages.
    pub fn seal<T: Serialize>(&mut self, msg: &T) -> Result<Vec<Vec<u8>>> {
        let body = serde_json::to_vec(msg)?;
        let chunks: Vec<&[u8]> = if body.is_empty() {
            vec![&[]]
        } else {
            body.chunks(CHUNK).collect()
        };
        let last = chunks.len() - 1;
        let mut out = Vec::with_capacity(chunks.len());
        for (i, chunk) in chunks.into_iter().enumerate() {
            let mut plain = Vec::with_capacity(chunk.len() + 1);
            plain.push(u8::from(i != last));
            plain.extend_from_slice(chunk);
            let mut buf = vec![0u8; plain.len() + 16];
            let n = self.transport.write_message(&plain, &mut buf)?;
            buf.truncate(n);
            out.push(buf);
        }
        Ok(out)
    }

    /// Decrypts one wire message; returns the message once its last chunk came.
    pub fn open<T: for<'de> Deserialize<'de>>(&mut self, wire: &[u8]) -> Result<Option<T>> {
        let mut buf = vec![0u8; wire.len()];
        let n = self.transport.read_message(wire, &mut buf)?;
        let (&flag, chunk) = buf[..n].split_first().ok_or(Error::Frame("empty chunk"))?;
        self.partial.extend_from_slice(chunk);
        if self.partial.len() > 16 * 1024 * 1024 {
            return Err(Error::Frame("message too large"));
        }
        if flag == 1 {
            return Ok(None);
        }
        let whole = std::mem::take(&mut self.partial);
        Ok(Some(serde_json::from_slice(&whole)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyPair;
    use crate::noise::{self, Hello1, Hello2};

    fn pair() -> (Session, Session) {
        let daemon = KeyPair::generate();
        let device = KeyPair::generate();
        let mut i = noise::initiator(noise::SESSION, &device, &daemon.public, None).unwrap();
        let mut r = noise::responder(noise::SESSION, &daemon).unwrap();
        let m1 = noise::write(&mut i, &Hello1::now()).unwrap();
        let _: Hello1 = noise::read(&mut r, &m1).unwrap();
        let m2 = noise::write(&mut r, &Hello2 { api: 1 }).unwrap();
        let _: Hello2 = noise::read(&mut i, &m2).unwrap();
        (
            Session::new(i.into_transport_mode().unwrap()),
            Session::new(r.into_transport_mode().unwrap()),
        )
    }

    #[test]
    fn a_big_message_goes_in_chunks_and_arrives_whole() {
        let (mut a, mut b) = pair();
        let big = "x".repeat(200_000);
        let wires = a.seal(&big).unwrap();
        assert!(wires.len() > 1);
        let mut got = None;
        for w in &wires {
            got = b.open::<String>(w).unwrap();
        }
        assert_eq!(got.unwrap(), big);
    }

    #[test]
    fn a_replayed_or_tampered_message_is_refused() {
        let (mut a, mut b) = pair();
        let first = a.seal(&"one").unwrap().remove(0);
        assert_eq!(b.open::<String>(&first).unwrap().unwrap(), "one");
        assert!(b.open::<String>(&first).is_err(), "a replay must fail");

        let (mut a, mut b) = pair();
        let mut w = a.seal(&"two").unwrap().remove(0);
        w[3] ^= 1;
        assert!(
            b.open::<String>(&w).is_err(),
            "a tampered message must fail"
        );
    }
}
