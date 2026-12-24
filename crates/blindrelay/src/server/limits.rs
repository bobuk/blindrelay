//! Abuse limits of the relay: new device connections per IP, messages per
//! second per channel, channels per daemon, daemons and the frame size.

use std::net::IpAddr;
use std::num::NonZeroU32;

use axum::http::HeaderMap;
use governor::{DefaultDirectRateLimiter, DefaultKeyedRateLimiter, Quota, RateLimiter};

/// The numbers.
#[derive(Debug, Clone)]
pub struct Limits {
    /// New device connections per IP per minute.
    pub connects_per_minute: u32,
    /// Messages per second on one channel.
    pub messages_per_second: u32,
    /// Open device channels per daemon.
    pub channels_per_daemon: usize,
    /// The largest message, in bytes.
    pub max_frame: usize,
    /// Daemons connected at the same time.
    pub max_daemons: usize,
    /// The relay is behind a reverse proxy: the address of a client is the last one in
    /// `X-Forwarded-For`, which the proxy adds. Leave it off without a proxy: then the header is
    /// the client's own word and would let it walk around the limit.
    pub behind_proxy: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            connects_per_minute: 60,
            messages_per_second: 200,
            channels_per_daemon: 64,
            max_frame: crate::MAX_FRAME,
            max_daemons: 10_000,
            behind_proxy: false,
        }
    }
}

/// How many client addresses are kept before the old ones are dropped.
const KEPT_ADDRESSES: usize = 10_000;

/// The limiters built from [`Limits`].
pub(crate) struct Guard {
    pub limits: Limits,
    connects: DefaultKeyedRateLimiter<IpAddr>,
}

impl Guard {
    pub fn new(limits: Limits) -> Guard {
        let per_minute = NonZeroU32::new(limits.connects_per_minute.max(1)).expect("non-zero");
        Guard {
            connects: RateLimiter::keyed(Quota::per_minute(per_minute)),
            limits,
        }
    }

    /// The address the limits count for: the peer, or what the proxy says it is.
    pub fn client(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        if !self.limits.behind_proxy {
            return peer;
        }
        let last = headers.get_all("x-forwarded-for").iter().next_back();
        last.and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(peer)
    }

    /// Whether a new device connection from `ip` is allowed now.
    pub fn connect_ok(&self, ip: IpAddr) -> bool {
        // Addresses that came long ago leave the table, so strangers cannot fill the memory.
        if self.connects.len() > KEPT_ADDRESSES {
            self.connects.retain_recent();
        }
        self.connects.check_key(&ip).is_ok()
    }

    /// A message limiter for one new channel.
    pub fn channel(&self) -> DefaultDirectRateLimiter {
        let per_second = NonZeroU32::new(self.limits.messages_per_second.max(1)).expect("non-zero");
        RateLimiter::direct(Quota::per_second(per_second))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_beyond_the_quota_are_refused_per_ip() {
        let g = Guard::new(Limits {
            connects_per_minute: 2,
            ..Limits::default()
        });
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        let b: IpAddr = "10.0.0.2".parse().unwrap();
        assert!(g.connect_ok(a) && g.connect_ok(a));
        assert!(!g.connect_ok(a));
        assert!(g.connect_ok(b));
    }

    #[test]
    fn the_forwarded_address_counts_only_behind_a_proxy() {
        let peer: IpAddr = "127.0.0.1".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "10.9.9.9, 10.0.0.7".parse().unwrap());
        let direct = Guard::new(Limits::default());
        assert_eq!(direct.client(peer, &headers), peer);
        let proxied = Guard::new(Limits {
            behind_proxy: true,
            ..Limits::default()
        });
        // The last address is the proxy's word; the ones before it are the client's.
        assert_eq!(proxied.client(peer, &headers).to_string(), "10.0.0.7");
        assert_eq!(proxied.client(peer, &HeaderMap::new()), peer);
    }
}
