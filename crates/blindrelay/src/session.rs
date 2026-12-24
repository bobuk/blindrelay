//! An encrypted session after the handshake. A JSON message is split into
//! chunks that fit one Noise message; each chunk starts with a flag byte
//! (1 = more follows, 0 = last). Noise counts messages, so a replayed,
//! dropped or reordered chunk makes decryption fail and the session ends.

use serde::{Deserialize, Serialize};
use snow::TransportState;

use crate::{Error, MAX_MESSAGE, Result};

/// The largest plaintext of one Noise message (65535 minus the tag).
const CHUNK: usize = 65_535 - 16 - 1;

/// A device sends a long message in groups of this many chunks with a pause after each: the relay
/// ends a channel over its message rate, and a daemon ends one whose queue is full.
pub(crate) const GROUP: usize = 16;
pub(crate) const PAUSE: std::time::Duration = std::time::Duration::from_millis(150);

/// Fails with [`Error::TooLarge`] when the JSON of a message is over [`MAX_MESSAGE`].
pub(crate) fn check_size<T: Serialize>(msg: &T) -> Result<()> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, msg)?;
    if count.0 > MAX_MESSAGE {
        return Err(Error::TooLarge);
    }
    Ok(())
}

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

    /// Encrypts a message into one or more wire messages. A message over [`MAX_MESSAGE`] is
    /// [`Error::TooLarge`]; nothing of it is encrypted, so the session can go on.
    pub fn seal<T: Serialize>(&mut self, msg: &T) -> Result<Vec<Vec<u8>>> {
        let body = serde_json::to_vec(msg)?;
        if body.len() > MAX_MESSAGE {
            return Err(Error::TooLarge);
        }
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
        if self.partial.len() + chunk.len() > MAX_MESSAGE {
            return Err(Error::TooLarge);
        }
        self.partial.extend_from_slice(chunk);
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
    fn a_message_of_16_mib_passes_and_one_byte_more_does_not() {
        let (mut a, mut b) = pair();
        // The quotes of the JSON text count too.
        let over = "x".repeat(MAX_MESSAGE - 1);
        assert!(matches!(a.seal(&over), Err(Error::TooLarge)));
        assert!(matches!(check_size(&over), Err(Error::TooLarge)));
        let full = &over[1..];
        check_size(&full).unwrap();
        // The refused message took no nonce: the session goes on.
        let mut got = None;
        for w in a.seal(&full).unwrap() {
            got = b.open::<String>(&w).unwrap();
        }
        assert_eq!(got.unwrap().len(), MAX_MESSAGE - 2);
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
