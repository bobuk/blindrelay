//! A daemon proves to the relay that it owns its static key before the relay
//! routes devices to it: the relay sends an ephemeral X25519 key and a nonce,
//! the daemon answers with an HMAC keyed by the shared secret of the two keys.
//! Without the private key nobody can register under a daemon's id.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::keys::KeyPair;

// Part of the v1 protocol. The name is from the project this code began in; another label would
// cut off every daemon that registers with this one.
const LABEL: &[u8] = b"cm-relay-register-v1";

/// The relay's side of one challenge.
pub struct Challenge {
    secret: x25519_dalek::StaticSecret,
    pub eph: [u8; 32],
    pub nonce: [u8; 32],
}

impl Challenge {
    /// A new challenge with a fresh ephemeral key and nonce.
    pub fn new() -> Challenge {
        let secret = x25519_dalek::StaticSecret::from(crate::random::<32>());
        let eph = x25519_dalek::PublicKey::from(&secret).to_bytes();
        Challenge {
            secret,
            eph,
            nonce: crate::random::<32>(),
        }
    }

    /// Whether `mac` proves ownership of `key` for this challenge.
    pub fn verify(&self, key: &[u8; 32], mac: &[u8; 32]) -> bool {
        let shared = self
            .secret
            .diffie_hellman(&x25519_dalek::PublicKey::from(*key));
        hmac_of(shared.as_bytes(), &self.nonce, key)
            .verify_slice(mac)
            .is_ok()
    }
}

impl Default for Challenge {
    fn default() -> Self {
        Challenge::new()
    }
}

/// The daemon's answer to a challenge.
pub fn answer(keys: &KeyPair, eph: &[u8; 32], nonce: &[u8; 32]) -> [u8; 32] {
    let secret = x25519_dalek::StaticSecret::from(keys.private);
    let shared = secret.diffie_hellman(&x25519_dalek::PublicKey::from(*eph));
    let m = hmac_of(shared.as_bytes(), nonce, &keys.public);
    m.finalize().into_bytes().into()
}

fn hmac_of(shared: &[u8], nonce: &[u8; 32], key: &[u8; 32]) -> Hmac<Sha256> {
    let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(shared).expect("any key length works");
    m.update(LABEL);
    m.update(nonce);
    m.update(key);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_proves_and_another_key_does_not() {
        let owner = KeyPair::generate();
        let other = KeyPair::generate();
        let ch = Challenge::new();
        let mac = answer(&owner, &ch.eph, &ch.nonce);
        assert!(ch.verify(&owner.public, &mac));
        // Someone who only knows the owner's public key cannot prove it.
        let forged = answer(&other, &ch.eph, &ch.nonce);
        assert!(!ch.verify(&owner.public, &forged));
        // An answer to another challenge does not replay.
        let again = Challenge::new();
        assert!(!again.verify(&owner.public, &mac));
    }
}
