//! What the relay or a stranger can try: a tampered message, a replayed
//! first message, a forged daemon registration, too many connections.
mod common;

use std::time::Duration;

use blindrelay::device;
use blindrelay::envelope::DeviceMsg;
use blindrelay::frame::RelayFrame;
use blindrelay::keys::{self, KeyPair};
use blindrelay::noise::{self, Hello1, Hello2};
use blindrelay::server::Limits;
use blindrelay::session::Session;
use common::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn raw(w: &World) -> Ws {
    let url = format!(
        "{}/v1/device/{}",
        w.relay_url,
        keys::daemon_id(&w.daemon_key)
    );
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

/// The next binary message, or `None` when the connection closes.
async fn next(ws: &mut Ws) -> Option<Vec<u8>> {
    loop {
        match tokio::time::timeout(WAIT, ws.next()).await.ok()?? {
            Ok(Message::Binary(b)) => return Some(b.to_vec()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

async fn paired_phone(w: &World) -> KeyPair {
    let phone = KeyPair::generate();
    device::pair(PREFIX, &w.daemon.offer(None).code, &phone, "P", "phone")
        .await
        .unwrap();
    phone
}

#[tokio::test]
async fn a_tampered_message_ends_the_session() {
    let w = world(Limits::default()).await;
    let phone = paired_phone(&w).await;
    let mut ws = raw(&w).await;
    let mut hs = noise::initiator(noise::SESSION, &phone, &w.daemon_key, None).unwrap();
    let mut first = vec![noise::KIND_SESSION];
    first.extend(noise::write(&mut hs, &Hello1::now()).unwrap());
    ws.send(Message::Binary(first.into())).await.unwrap();
    let _: Hello2 = noise::read(&mut hs, &next(&mut ws).await.unwrap()).unwrap();
    let mut s = Session::new(hs.into_transport_mode().unwrap());
    let mut wire = s.seal(&DeviceMsg::Hello { api: 1 }).unwrap().remove(0);
    wire[5] ^= 0x40;
    ws.send(Message::Binary(wire.into())).await.unwrap();
    assert!(
        next(&mut ws).await.is_none(),
        "the daemon must close the channel"
    );
}

#[tokio::test]
async fn a_replayed_first_message_gets_no_answer() {
    let w = world(Limits::default()).await;
    let phone = paired_phone(&w).await;
    let mut hs = noise::initiator(noise::SESSION, &phone, &w.daemon_key, None).unwrap();
    let mut first = vec![noise::KIND_SESSION];
    first.extend(noise::write(&mut hs, &Hello1::now()).unwrap());
    let mut ws = raw(&w).await;
    ws.send(Message::Binary(first.clone().into()))
        .await
        .unwrap();
    assert!(next(&mut ws).await.is_some());
    let mut again = raw(&w).await;
    again.send(Message::Binary(first.into())).await.unwrap();
    assert!(next(&mut again).await.is_none(), "a replay must be refused");
}

#[tokio::test]
async fn a_forged_registration_is_refused() {
    let w = world(Limits::default()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}/v1/daemon", w.relay_url))
        .await
        .unwrap();
    let challenge = next(&mut ws).await.unwrap();
    assert!(matches!(
        RelayFrame::decode(&challenge).unwrap(),
        RelayFrame::Challenge { .. }
    ));
    // Claim the real daemon's key without its private key.
    let forged = RelayFrame::Register {
        key: w.daemon_key,
        mac: [0; 32],
    };
    ws.send(Message::Binary(forged.encode().into()))
        .await
        .unwrap();
    assert!(next(&mut ws).await.is_none());
    // The real daemon is still the one registered.
    assert_eq!(w.relay.daemon_ids(), vec![w.daemon.id().to_string()]);
}

#[tokio::test]
async fn an_unknown_daemon_and_too_many_connections_are_refused() {
    let w = world(Limits {
        connects_per_minute: 2,
        ..Limits::default()
    })
    .await;
    let nobody = format!("{}/v1/device/{}", w.relay_url, "00".repeat(16));
    assert!(tokio_tungstenite::connect_async(nobody).await.is_err());
    // The quota is per IP and the refused attempt above counted too.
    let _ok = raw(&w).await;
    let url = format!(
        "{}/v1/device/{}",
        w.relay_url,
        keys::daemon_id(&w.daemon_key)
    );
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(tokio_tungstenite::connect_async(url).await.is_err());
}
