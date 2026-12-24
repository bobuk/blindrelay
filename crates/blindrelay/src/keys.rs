//! Static X25519 keys of daemons and devices, and the daemon id the relay
//! routes by.

use sha2::{Digest, Sha256};

/// A static X25519 key pair (the same keys Noise uses).
#[derive(Clone)]
pub struct KeyPair {
    pub private: [u8; 32],
    pub public: [u8; 32],
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "KeyPair({})", hex::encode(self.public))
    }
}

impl KeyPair {
    /// A new random key pair.
    pub fn generate() -> KeyPair {
        let private = crate::random::<32>();
        KeyPair::from_private(private)
    }

    /// The key pair of a stored private key.
    pub fn from_private(private: [u8; 32]) -> KeyPair {
        let secret = x25519_dalek::StaticSecret::from(private);
        let public = x25519_dalek::PublicKey::from(&secret).to_bytes();
        KeyPair {
            private: secret.to_bytes(),
            public,
        }
    }
}

/// The id a daemon is routed by: the first 16 bytes of SHA-256 of its public
/// key, in hex. Anyone who knows the public key (from the QR) knows the id.
pub fn daemon_id(public: &[u8; 32]) -> String {
    let digest = Sha256::digest(public);
    hex::encode(&digest[..16])
}

/// The id of a paired device: the first 8 bytes of SHA-256 of its key, in hex.
pub fn device_id(public: &[u8; 32]) -> String {
    let digest = Sha256::digest(public);
    hex::encode(&digest[..8])
}

/// A 32-byte value from a slice, or `None` when the length is wrong.
pub fn to32(bytes: &[u8]) -> Option<[u8; 32]> {
    bytes.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_key_gives_the_same_public_key() {
        let a = KeyPair::generate();
        let b = KeyPair::from_private(a.private);
        assert_eq!(a.public, b.public);
        assert_eq!(daemon_id(&a.public).len(), 32);
        assert_eq!(device_id(&a.public).len(), 16);
    }
}
