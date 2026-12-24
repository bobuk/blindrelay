//! Pairing, a request over the encrypted session, one-time codes, revoking.
mod common;

use blindrelay::device;
use blindrelay::devices::DeviceStore;
use blindrelay::keys::KeyPair;
use blindrelay::server::Limits;
use common::*;
use serde_json::json;

#[tokio::test]
async fn a_device_pairs_then_calls_the_api() {
    let w = world(Limits::default()).await;
    let code = w.daemon.offer(None).code;
    let phone = KeyPair::generate();
    let paired = device::pair(PREFIX, &code, &phone, "Phone", "phone")
        .await
        .unwrap();
    assert_eq!(paired.daemon, w.daemon_key);
    assert_eq!(paired.api, blindrelay::API_VERSION);
    assert_eq!(w.devices.list().len(), 1);

    let s = device::connect(&paired.relay, &paired.daemon, &phone)
        .await
        .unwrap();
    assert_eq!(s.device_id, paired.device_id);
    let r = s
        .request("GET", "/api/board", Some(json!({"x": 1})))
        .await
        .unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.body["path"], "/api/board");
    assert_eq!(r.body["device"], "Phone");
}

#[tokio::test]
async fn a_code_pairs_once_and_a_forged_secret_fails() {
    let w = world(Limits::default()).await;
    let code = w.daemon.offer(None).code;
    device::pair(PREFIX, &code, &KeyPair::generate(), "A", "app")
        .await
        .unwrap();
    assert!(
        device::pair(PREFIX, &code, &KeyPair::generate(), "B", "app")
            .await
            .is_err()
    );

    let mut forged =
        blindrelay::pairing::PairingCode::parse(PREFIX, &w.daemon.offer(None).code).unwrap();
    forged.secret[0] ^= 1;
    assert!(
        device::pair(
            PREFIX,
            &forged.to_text(PREFIX),
            &KeyPair::generate(),
            "C",
            "app"
        )
        .await
        .is_err()
    );
    assert_eq!(w.devices.list().len(), 1);
}

#[tokio::test]
async fn an_unpaired_device_cannot_open_a_session() {
    let w = world(Limits::default()).await;
    let stranger = KeyPair::generate();
    assert!(
        device::connect(&w.relay_url, &w.daemon_key, &stranger)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn revoking_ends_the_live_session_and_refuses_the_next() {
    let w = world(Limits::default()).await;
    let phone = KeyPair::generate();
    let p = device::pair(PREFIX, &w.daemon.offer(None).code, &phone, "P", "phone")
        .await
        .unwrap();
    let s = device::connect(&p.relay, &p.daemon, &phone).await.unwrap();
    assert!(w.daemon.revoke(&p.device_id));
    eventually(|| s.revoked() && s.ended()).await;
    assert!(device::connect(&p.relay, &p.daemon, &phone).await.is_err());
}

#[tokio::test]
async fn the_store_learns_which_offer_a_device_came_with() {
    let w = world(Limits::default()).await;
    let offer = w.daemon.offer(None);
    let phone = KeyPair::generate();
    // A name is the device's own word: it comes short and with no control characters.
    let name = format!("My\n{}", "x".repeat(200));
    device::pair(PREFIX, &offer.code, &phone, &name, "tablet")
        .await
        .unwrap();
    let paired = w.devices.list().remove(0);
    assert_eq!(paired.kind, "tablet");
    assert_eq!(paired.name.chars().count(), 64);
    assert!(paired.name.starts_with("Myx"));
    assert_eq!(w.devices.offer_of(&paired.id), Some(offer.id));
    let other = device::pair("other1", &w.daemon.offer(None).code, &phone, "P", "phone").await;
    assert!(other.is_err(), "the code of another product");
}

#[tokio::test]
async fn the_library_answers_a_ping_itself() {
    let w = world(Limits::default()).await;
    let phone = KeyPair::generate();
    let p = device::pair(PREFIX, &w.daemon.offer(None).code, &phone, "P", "phone")
        .await
        .unwrap();
    let s = device::connect(&p.relay, &p.daemon, &phone).await.unwrap();
    let r = s.request("GET", blindrelay::PING_PATH, None).await.unwrap();
    assert_eq!((r.status, r.body), (204, serde_json::Value::Null));
}
