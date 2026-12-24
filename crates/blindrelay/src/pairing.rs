//! The pairing code, the text of a QR code: the product's prefix and a colon, then URL-safe
//! base64 of the daemon key, a one-time offer id and secret, and the relay URL. Whoever scans it can pair once, before the
//! offer expires; the secret never reaches the relay.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::{Error, Result};

/// How long an offer lives by default, in seconds.
pub const OFFER_TTL: u64 = 10 * 60;

/// What a pairing code carries. The prefix (`notes1`) names the product and the version of its
/// code, so a page refuses the code of another product.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingCode {
    pub daemon: [u8; 32],
    pub offer: [u8; 8],
    pub secret: [u8; 32],
    pub relay: String,
}

impl PairingCode {
    /// A fresh code for a daemon key and relay URL.
    pub fn fresh(daemon: [u8; 32], relay: &str) -> PairingCode {
        PairingCode {
            daemon,
            offer: crate::random::<8>(),
            secret: crate::random::<32>(),
            relay: relay.to_string(),
        }
    }

    /// The text of the code (QR content).
    pub fn to_text(&self, prefix: &str) -> String {
        let mut bytes = Vec::with_capacity(72 + self.relay.len());
        bytes.extend_from_slice(&self.daemon);
        bytes.extend_from_slice(&self.offer);
        bytes.extend_from_slice(&self.secret);
        bytes.extend_from_slice(self.relay.as_bytes());
        format!("{prefix}:{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Reads a code; spaces and line breaks (from a terminal copy) are ignored.
    pub fn parse(prefix: &str, text: &str) -> Result<PairingCode> {
        let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let body = clean
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix(':'))
            .ok_or(Error::Code("the prefix is of another product"))?;
        let bytes = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| Error::Code("not base64"))?;
        if bytes.len() < 72 {
            return Err(Error::Code("too short"));
        }
        let relay = String::from_utf8(bytes[72..].to_vec())
            .map_err(|_| Error::Code("relay is not text"))?;
        Ok(PairingCode {
            daemon: bytes[..32].try_into().map_err(|_| Error::Code("key"))?,
            offer: bytes[32..40].try_into().map_err(|_| Error::Code("offer"))?,
            secret: bytes[40..72]
                .try_into()
                .map_err(|_| Error::Code("secret"))?,
            relay,
        })
    }

    /// The offer id as the daemon stores it.
    pub fn offer_id(&self) -> String {
        hex::encode(self.offer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_round_trips_and_ignores_line_breaks() {
        let code = PairingCode::fresh([5; 32], "wss://relay.example");
        let text = code.to_text("notes1");
        assert!(text.starts_with("notes1:"));
        let broken = format!("{}\n{}", &text[..20], &text[20..]);
        assert_eq!(PairingCode::parse("notes1", &broken).unwrap(), code);
    }

    #[test]
    fn a_wrong_code_says_why() {
        assert!(matches!(
            PairingCode::parse("notes1", "xx"),
            Err(Error::Code(_))
        ));
        assert!(matches!(
            PairingCode::parse("notes1", "notes1:AAAA"),
            Err(Error::Code("too short"))
        ));
        assert!(matches!(
            PairingCode::parse("notes1", "notes1:!!"),
            Err(Error::Code("not base64"))
        ));
    }
    #[test]
    fn a_code_of_another_product_is_refused() {
        let text = PairingCode::fresh([5; 32], "wss://relay.example").to_text("other1");
        assert!(PairingCode::parse("other1", &text).is_ok());
        assert!(PairingCode::parse("notes1", &text).is_err());
        assert!(PairingCode::parse("other", &text).is_err());
    }
}
