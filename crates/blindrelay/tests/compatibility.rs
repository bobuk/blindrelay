//! API 1 and API 2 peers together: the current device and daemon
//! against strict v1 peers, and the commands each pair of versions sends.
mod common;
#[path = "compatibility/peers.rs"]
mod peers;

use blindrelay::device::{self, DeviceSession};
use blindrelay::envelope::ApiEvent;
use blindrelay::keys::KeyPair;
use blindrelay::server::{self, Limits};
use common::*;
use peers::{DaemonPeer, DevicePeer};
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;

async fn seq(rx: &mut Receiver<ApiEvent>) -> u64 {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("no event came")
        .expect("the stream ended")
        .seq
}

async fn ends(rx: &mut Receiver<ApiEvent>) {
    let next = tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("stream stayed open");
    assert!(next.is_none(), "unexpected event {next:?}");
}

async fn current_with(peer_api: u32, limits: Limits) -> (Box<DaemonPeer>, DeviceSession, String) {
    let (relay, _) = server::spawn_local(limits).await.unwrap();
    let peer = Box::new(DaemonPeer::start(&relay, peer_api).await);
    let s = device::connect(&relay, &peer.public, &KeyPair::generate())
        .await
        .unwrap();
    (peer, s, relay)
}

fn hello(api: u32) -> Value {
    json!({"t": "hello", "api": api})
}

#[tokio::test]
async fn v2_device_with_v2_daemon_resubscribes_on_one_session() {
    let (peer, s, _) = current_with(2, Limits::default()).await;
    assert_eq!(s.common_api(), 2);
    for i in 0..3 {
        peer.emit(json!(i));
    }
    let mut first = s.subscribe(0).await.unwrap();
    for want in 1..=3 {
        assert_eq!(seq(&mut first).await, want);
    }
    let mut second = s.subscribe(2).await.unwrap();
    // The peer sends one frame of the old stream before `Subscribed`: it is dropped.
    assert_eq!(seq(&mut second).await, 3);
    ends(&mut first).await;
    assert_eq!(peer.emit(json!("live")), 4);
    assert_eq!(seq(&mut second).await, 4);
    assert_eq!(
        peer.commands(),
        vec![vec![
            hello(2),
            json!({"t": "subscribe", "after": 0}),
            json!({"t": "resubscribe", "after": 2, "id": 2}),
        ]]
    );
}

#[tokio::test]
async fn v2_device_with_strict_v1_daemon_opens_one_session_per_extra_stream() {
    let (peer, s, _) = current_with(1, Limits::default()).await;
    assert_eq!((s.api, s.common_api()), (1, 1));
    for i in 0..3 {
        peer.emit(json!(i));
    }
    let mut live = s.subscribe(2).await.unwrap();
    let mut history = s.subscribe(0).await.unwrap();
    let mut third = s.subscribe(1).await.unwrap();
    // Each channel keeps its own cursor.
    assert_eq!(seq(&mut live).await, 3);
    for want in 1..=3 {
        assert_eq!(seq(&mut history).await, want);
    }
    assert_eq!(seq(&mut third).await, 2);
    assert_eq!(seq(&mut third).await, 3);
    assert_eq!(peer.emit(json!("live")), 4);
    for rx in [&mut live, &mut history, &mut third] {
        assert_eq!(seq(rx).await, 4);
    }
    // Calls still go on the first session.
    let r = s.request("GET", "/api/status", None).await.unwrap();
    assert_eq!(r.body, json!("/api/status"));
    assert_eq!(
        peer.commands(),
        vec![
            vec![
                hello(2),
                json!({"t": "subscribe", "after": 2}),
                json!({"t": "request", "id": 1, "method": "GET", "path": "/api/status", "body": null}),
            ],
            vec![hello(2), json!({"t": "subscribe", "after": 0})],
            vec![hello(2), json!({"t": "subscribe", "after": 1})],
        ]
    );
    assert_eq!(
        peer.closed(),
        0,
        "a strict v1 daemon got a message it does not know"
    );
}

#[tokio::test]
async fn v1_extra_stream_closes_with_its_consumer_and_its_slot_is_reused() {
    let limits = Limits {
        channels_per_daemon: 2,
        ..Limits::default()
    };
    let (relay_url, relay) = server::spawn_local(limits).await.unwrap();
    let peer = DaemonPeer::start(&relay_url, 1).await;
    let s = device::connect(&relay_url, &peer.public, &KeyPair::generate())
        .await
        .unwrap();
    peer.emit(json!("a"));
    let mut live = s.subscribe(1).await.unwrap();
    let extra = s.subscribe(0).await.unwrap();
    eventually(|| relay.channels(&peer.id) == 2).await;
    drop(extra);
    eventually(|| relay.channels(&peer.id) == 1).await;
    eventually(|| peer.closed() == 1).await;
    // The freed slot takes the next stream, with its own cursor.
    let mut reopened = s.subscribe(0).await.unwrap();
    assert_eq!(seq(&mut reopened).await, 1);
    assert_eq!(peer.emit(json!("b")), 2);
    assert_eq!(seq(&mut live).await, 2);
    assert_eq!(seq(&mut reopened).await, 2);
    assert_eq!(relay.channels(&peer.id), 2);
    assert!(!s.ended());
}

#[tokio::test]
async fn v1_channel_limit_fails_only_the_new_stream() {
    let limits = Limits {
        channels_per_daemon: 2,
        ..Limits::default()
    };
    let (relay_url, relay) = server::spawn_local(limits).await.unwrap();
    let peer = DaemonPeer::start(&relay_url, 1).await;
    let s = device::connect(&relay_url, &peer.public, &KeyPair::generate())
        .await
        .unwrap();
    let mut live = s.subscribe(0).await.unwrap();
    let mut extra = s.subscribe(0).await.unwrap();
    eventually(|| relay.channels(&peer.id) == 2).await;
    assert!(s.subscribe(0).await.is_err(), "the relay is full");
    assert_eq!(peer.emit(json!("still here")), 1);
    assert_eq!(seq(&mut live).await, 1);
    assert_eq!(seq(&mut extra).await, 1);
    assert!(!s.ended());
    let r = s.request("GET", "/after", None).await.unwrap();
    assert_eq!(r.body, json!("/after"));
}

#[tokio::test]
async fn strict_v1_device_with_v2_daemon_pairs_subscribes_and_is_revoked() {
    let w = world(Limits::default()).await;
    let key = KeyPair::generate();
    let mut d = DevicePeer::pair(&w.daemon.offer(None).code, &key, 1).await;
    let welcome = d.next().await.unwrap().expect("a v1 welcome");
    assert_eq!(welcome["t"], "welcome");
    assert_eq!(welcome["api"], 2);
    let device_id = welcome["device"].as_str().unwrap().to_string();
    drop(d);

    let mut d = DevicePeer::connect(&w.relay_url, &w.daemon_key, &key, 1).await;
    assert_eq!(d.next().await.unwrap().unwrap()["t"], "welcome");
    w.api.emit(json!("a"));
    d.send(&json!({"t": "subscribe", "after": 0})).await;
    let e = d.next().await.unwrap().unwrap();
    assert_eq!(
        (e["t"].as_str(), e["seq"].as_u64()),
        (Some("event"), Some(1))
    );
    d.send(&json!({"t": "request", "id": 7, "method": "GET", "path": "/x"}))
        .await;
    let r = d.next().await.unwrap().unwrap();
    assert_eq!(
        (r["t"].as_str(), r["id"].as_u64()),
        (Some("response"), Some(7))
    );
    // A second plain Subscribe is base v1: it replaces the stream, no marker.
    d.send(&json!({"t": "subscribe", "after": 0})).await;
    let e = d.next().await.unwrap().expect("only v1 messages");
    assert_eq!(
        (e["t"].as_str(), e["seq"].as_u64()),
        (Some("event"), Some(1))
    );
    w.api.emit(json!("b"));
    let e = d.next().await.unwrap().expect("only v1 messages");
    assert_eq!(e["seq"], 2);

    assert!(w.daemon.revoke(&device_id));
    let r = d.next().await.unwrap().expect("revoked is v1");
    assert_eq!(r["t"], "revoked");
}

#[tokio::test]
async fn v2_daemon_refuses_resubscribe_from_a_v1_device() {
    let w = world(Limits::default()).await;
    let key = KeyPair::generate();
    device::pair(PREFIX, &w.daemon.offer(None).code, &key, "v1", "phone")
        .await
        .unwrap();
    let mut d = DevicePeer::connect(&w.relay_url, &w.daemon_key, &key, 1).await;
    assert_eq!(d.next().await.unwrap().unwrap()["t"], "welcome");
    d.send(&json!({"t": "resubscribe", "after": 0, "id": 2}))
        .await;
    let r = d.next().await.unwrap().expect("refused is v1");
    assert_eq!(r["t"], "refused");
    assert!(d.next().await.is_none(), "the channel stays open");
}

#[tokio::test]
async fn v2_daemon_confirms_resubscribe_from_a_v2_device_before_the_backlog() {
    let w = world(Limits::default()).await;
    let key = KeyPair::generate();
    device::pair(PREFIX, &w.daemon.offer(None).code, &key, "v2", "phone")
        .await
        .unwrap();
    let mut d = DevicePeer::connect(&w.relay_url, &w.daemon_key, &key, 2).await;
    assert_eq!(d.next().await.unwrap().unwrap()["api"], 2);
    w.api.emit(json!("a"));
    d.send(&json!({"t": "subscribe", "after": 0})).await;
    assert_eq!(d.next().await.unwrap().unwrap()["seq"], 1);
    d.send(&json!({"t": "resubscribe", "after": 0, "id": 2}))
        .await;
    assert_eq!(
        d.next().await.unwrap().unwrap(),
        json!({"t": "subscribed", "id": 2})
    );
    assert_eq!(d.next().await.unwrap().unwrap()["seq"], 1);
}

#[tokio::test]
async fn v2_device_with_v2_daemon_resumes_without_old_frames() {
    let w = world(Limits::default()).await;
    let key = KeyPair::generate();
    let p = device::pair(PREFIX, &w.daemon.offer(None).code, &key, "v2", "app")
        .await
        .unwrap();
    assert_eq!(p.api, 2);
    let s = device::connect(&p.relay, &p.daemon, &key).await.unwrap();
    for i in 0..5 {
        w.api.emit(json!(i));
    }
    let mut first = s.subscribe(0).await.unwrap();
    assert_eq!(seq(&mut first).await, 1);
    let mut second = s.subscribe(3).await.unwrap();
    assert_eq!(seq(&mut second).await, 4);
    assert_eq!(seq(&mut second).await, 5);
    assert_eq!(w.relay.channels(w.daemon.id()), 1);
}

#[cfg(feature = "bridge")]
mod bridge {
    use super::*;
    use blindrelay::HTTP_PATH;
    use blindrelay::bridge::http::{Request, Response};
    use blindrelay::bridge::{Bridge, HttpHandler};
    use blindrelay::daemon::{self, DaemonConfig};
    use blindrelay::devices::{DeviceInfo, MemoryDevices};
    use futures_util::future::BoxFuture;
    use std::sync::Arc;

    struct Hello;

    impl HttpHandler for Hello {
        fn request(
            &self,
            _: DeviceInfo,
            _: Request<Vec<u8>>,
        ) -> BoxFuture<'static, Response<Vec<u8>>> {
            Box::pin(async { Response::new(b"hello".to_vec()) })
        }
    }

    fn get() -> Value {
        json!({"method": "GET", "path": "/", "headers": [], "body": ""})
    }

    #[tokio::test]
    async fn a_strict_v1_device_opens_pages_calls_and_follows_events() {
        let (relay, _) = server::spawn_local(Limits::default()).await.unwrap();
        let (keys, api) = (KeyPair::generate(), TestApi::new());
        let daemon = daemon::spawn(DaemonConfig {
            relay: relay.clone(),
            prefix: PREFIX.into(),
            name: "test".into(),
            keys,
            handler: Arc::new(Bridge::with_api(Arc::new(Hello), api.clone())),
            devices: Arc::new(MemoryDevices::new()),
        });
        daemon.connected(WAIT).await.unwrap();
        let code = daemon.offer(None).code;
        let mut d = DevicePeer::pair(&code, &KeyPair::generate(), 1).await;
        assert_eq!(d.next().await.unwrap().unwrap()["t"], "welcome");
        let mut ask = async |msg: Value| {
            d.send(&msg).await;
            d.next().await.unwrap().expect("only v1 messages")
        };
        let request = |id: u64, path: &str| json!({"t": "request", "id": id, "method": "POST", "path": path, "body": get()});
        let page = ask(request(1, HTTP_PATH)).await;
        assert_eq!(
            page,
            json!({"t": "response", "id": 1, "status": 200,
                "body": {"status": 200, "headers": [], "body": "aGVsbG8="}})
        );
        assert_eq!(ask(request(2, "/.blindrelay/ping")).await["status"], 204);
        assert_eq!(ask(request(3, "/x")).await["body"]["path"], "/x");
        api.emit(json!("a"));
        assert_eq!(ask(json!({"t": "subscribe", "after": 0})).await["seq"], 1);
    }

    #[tokio::test]
    async fn a_daemon_with_no_bridge_gets_an_ordinary_call() {
        let (peer, s, _) = current_with(1, Limits::default()).await;
        let r = s.request("POST", HTTP_PATH, Some(get())).await.unwrap();
        assert_eq!(r.body, json!(HTTP_PATH));
        let sent =
            json!({"t": "request", "id": 1, "method": "POST", "path": HTTP_PATH, "body": get()});
        assert_eq!(peer.commands(), vec![vec![hello(2), sent]]);
        assert_eq!(peer.closed(), 0);
    }
}
