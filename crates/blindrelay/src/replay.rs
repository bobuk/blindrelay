//! A replayed first handshake message is refused: the daemon remembers the
//! nonces of fresh first messages for as long as their timestamp is fresh.
//! (Transport messages need no cache: Noise counts them, so a replayed or
//! reordered one fails to decrypt.)

use std::collections::HashMap;
use std::sync::Mutex;

/// The nonces seen within the freshness window.
#[derive(Debug, Default)]
pub struct ReplayCache {
    seen: Mutex<HashMap<String, u64>>,
}

impl ReplayCache {
    pub fn new() -> ReplayCache {
        ReplayCache::default()
    }

    /// Records a nonce at `ts`; false when it was already seen.
    pub fn first_time(&self, nonce: &str, now: u64) -> bool {
        let mut seen = self.seen.lock().expect("replay cache lock");
        seen.retain(|_, at| now.saturating_sub(*at) <= 2 * crate::noise::CLOCK_SKEW);
        if seen.contains_key(nonce) {
            return false;
        }
        seen.insert(nonce.to_string(), now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ReplayCache;

    #[test]
    fn a_nonce_counts_once_and_old_ones_are_forgotten() {
        let c = ReplayCache::new();
        assert!(c.first_time("a", 1000));
        assert!(!c.first_time("a", 1001));
        assert!(c.first_time("b", 1001));
        // Long after, the entry is gone (the timestamp check refuses it then).
        assert!(c.first_time("a", 5000));
    }
}
