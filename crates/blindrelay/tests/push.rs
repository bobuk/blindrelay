//! Web Push: the daemon encrypts to the subscription and signs with VAPID.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use blindrelay::push::{self, Subscription, Vapid};
use web_push_native::p256;

type Seen = Arc<Mutex<Option<(HeaderMap, Vec<u8>)>>>;

#[tokio::test]
async fn a_push_arrives_encrypted_and_signed() {
    let seen: Seen = Arc::default();
    let keep = seen.clone();
    let app = Router::new().route(
        "/push/abc",
        post(move |headers: HeaderMap, body: Bytes| async move {
            *keep.lock().unwrap() = Some((headers, body.to_vec()));
            StatusCode::CREATED
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // The browser's side: its key pair and auth secret.
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).unwrap();
    let ua = p256::SecretKey::from_slice(&raw).unwrap();
    let mut auth = [0u8; 16];
    getrandom::fill(&mut auth).unwrap();
    let ua_public = ua.public_key().to_sec1_bytes();
    let json = serde_json::json!({
        "endpoint": format!("http://{addr}/push/abc"),
        "keys": {"p256dh": URL_SAFE_NO_PAD.encode(ua_public), "auth": URL_SAFE_NO_PAD.encode(auth)},
    });
    let sub = Subscription::from_json(&json.to_string()).unwrap();
    assert!(sub.endpoint().ends_with("/push/abc"));

    let vapid = Vapid::generate("mailto:person@example.com");
    assert_eq!(
        URL_SAFE_NO_PAD.decode(vapid.public_key()).unwrap().len(),
        65
    );
    let status = push::send(
        &reqwest::Client::new(),
        &sub,
        &vapid,
        b"Holds work: 1",
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    assert_eq!(status, 201);

    let (headers, body) = seen.lock().unwrap().take().unwrap();
    assert_eq!(headers["content-encoding"], "aes128gcm");
    assert_eq!(headers["ttl"], "60");
    assert!(
        headers["authorization"]
            .to_str()
            .unwrap()
            .starts_with("vapid t=")
    );
    assert!(
        !body.windows(4).any(|w| w == b"Hold"),
        "the body must be encrypted"
    );
    let plain = web_push_native::decrypt(body, &ua, &auth.into()).unwrap();
    assert_eq!(plain, b"Holds work: 1");

    let again = Vapid::from_bytes(&vapid.to_bytes(), "mailto:person@example.com").unwrap();
    assert_eq!(again.public_key(), vapid.public_key());
}
