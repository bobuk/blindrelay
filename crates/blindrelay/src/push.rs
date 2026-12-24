//! Web Push: the daemon sends a push to the browser's push
//! service itself, an outgoing HTTPS request. The payload is encrypted to the
//! subscription (RFC 8291, aes128gcm) and signed with the daemon's VAPID key
//! (RFC 8292), so neither the relay nor the push service can read it.

use std::time::Duration;

use web_push_native::WebPushBuilder;
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair};

use crate::{Error, Result};

/// A browser's push subscription, as the page sends it
/// (`PushSubscription.toJSON()`: endpoint and the keys `p256dh`, `auth`).
#[derive(Clone, Debug)]
pub struct Subscription(WebPushBuilder);

impl Subscription {
    pub fn from_json(json: &str) -> Result<Subscription> {
        serde_json::from_str(json)
            .map(Subscription)
            .map_err(|e| Error::Push(format!("subscription: {e}")))
    }

    /// The push service URL.
    pub fn endpoint(&self) -> String {
        serde_json::to_value(&self.0)
            .ok()
            .and_then(|v| {
                v.get("endpoint")
                    .and_then(|e| e.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }
}

/// The daemon's VAPID key and contact.
pub struct Vapid {
    key: ES256KeyPair,
    contact: String,
}

impl Vapid {
    /// A new key; `contact` is a `mailto:` or `https:` URL of who runs the daemon.
    pub fn generate(contact: &str) -> Vapid {
        Vapid {
            key: ES256KeyPair::generate(),
            contact: contact.to_string(),
        }
    }

    /// A stored key (its raw private bytes).
    pub fn from_bytes(private: &[u8], contact: &str) -> Result<Vapid> {
        let key = ES256KeyPair::from_bytes(private).map_err(|e| Error::Push(e.to_string()))?;
        Ok(Vapid {
            key,
            contact: contact.to_string(),
        })
    }

    /// The private bytes to store.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.key.to_bytes()
    }

    /// The public key in the form `pushManager.subscribe` wants
    /// (`applicationServerKey`: URL-safe base64 of the uncompressed point).
    pub fn public_key(&self) -> String {
        use base64::Engine;
        let point = self.key.public_key().public_key().to_bytes_uncompressed();
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(point)
    }
}

/// Sends one push; returns the push service's HTTP status.
pub async fn send(
    client: &reqwest::Client,
    sub: &Subscription,
    vapid: &Vapid,
    payload: &[u8],
    ttl: Duration,
) -> Result<u16> {
    let request = sub
        .0
        .clone()
        .with_valid_duration(ttl)
        .with_vapid(&vapid.key, &vapid.contact)
        .build(payload.to_vec())
        .map_err(|e| Error::Push(e.to_string()))?;
    let (parts, body) = request.into_parts();
    let mut rb = client.post(parts.uri.to_string());
    for (name, value) in parts.headers.iter() {
        rb = rb.header(name.as_str(), value.as_bytes());
    }
    let res = rb
        .body(body)
        .send()
        .await
        .map_err(|e| Error::Push(e.to_string()))?;
    Ok(res.status().as_u16())
}
