//! The event stream: backlog, live events, resume after a reconnect of the
//! device and of the daemon.
mod common;

use blindrelay::Error;
use blindrelay::device;
use blindrelay::keys::KeyPair;
use blindrelay::server::Limits;
use common::*;
use serde_json::json;
use std::time::Duration;

async fn next_seq(rx: &mut tokio::sync::mpsc::Receiver<blindrelay::envelope::ApiEvent>) -> u64 {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .unwrap()
        .unwrap()
        .seq
}

#[tokio::test]
async fn events_come_from_the_backlog_then_live() {
    let w = world(Limits::default()).await;
    let phone = KeyPair::generate();
    let p = device::pair(PREFIX, &w.daemon.offer(None).code, &phone, "P", "phone")
        .await
        .unwrap();
    w.api.emit(json!("a"));
    w.api.emit(json!("b"));
    let s = device::connect(&p.relay, &p.daemon, &phone).await.unwrap();
    let mut rx = s.subscribe(0).await.unwrap();
    assert_eq!(next_seq(&mut rx).await, 1);
    assert_eq!(next_seq(&mut rx).await, 2);
    w.api.emit(json!("c"));
    assert_eq!(next_seq(&mut rx).await, 3);
}

#[tokio::test]
async fn a_device_resumes_after_it_reconnects() {
    let w = world(Limits::default()).await;
    let phone = KeyPair::generate();
    let p = device::pair(PREFIX, &w.daemon.offer(None).code, &phone, "P", "phone")
        .await
        .unwrap();
    let s = device::connect(&p.relay, &p.daemon, &phone).await.unwrap();
    let mut rx = s.subscribe(0).await.unwrap();
    w.api.emit(json!(1));
    let last = next_seq(&mut rx).await;
    drop(rx);
    drop(s);
    w.api.emit(json!(2));
    w.api.emit(json!(3));
    let s = device::connect(&p.relay, &p.daemon, &phone).await.unwrap();
    let mut rx = s.subscribe(last).await.unwrap();
    assert_eq!(next_seq(&mut rx).await, 2);
    assert_eq!(next_seq(&mut rx).await, 3);
}

#[tokio::test]
async fn the_daemon_reconnects_by_itself_and_devices_resume() {
    let w = world(Limits::default()).await;
    let phone = KeyPair::generate();
    let p = device::pair(PREFIX, &w.daemon.offer(None).code, &phone, "P", "phone")
        .await
        .unwrap();
    let s = device::connect(&p.relay, &p.daemon, &phone).await.unwrap();
    assert!(w.relay.kick(w.daemon.id()));
    eventually(|| s.ended()).await;
    eventually(|| w.relay.has_daemon(w.daemon.id())).await;
    w.api.emit(json!("after"));
    let s = device::connect(&p.relay, &p.daemon, &phone).await.unwrap();
    let mut rx = s.subscribe(0).await.unwrap();
    assert_eq!(next_seq(&mut rx).await, 1);
}

/// A call past its deadline fails alone: the session, a call made
/// at the same time and the stream go on, and the late reply finds no waiter.
#[tokio::test]
async fn a_timeout_keeps_the_session_and_ignores_the_late_reply() {
    let w = world(Limits::default()).await;
    let phone = KeyPair::generate();
    let p = device::pair(PREFIX, &w.daemon.offer(None).code, &phone, "P", "app")
        .await
        .unwrap();
    let s = std::sync::Arc::new(device::connect(&p.relay, &p.daemon, &phone).await.unwrap());
    let mut rx = s.subscribe(0).await.unwrap();
    let held = w.api.hold("/slow");
    let limit = Duration::from_secs(15);
    let slow = tokio::spawn({
        let s = s.clone();
        async move { s.request_with_timeout("GET", "/slow", None, limit).await }
    });
    held.started.await.unwrap();

    // Another call on the same session answers while the first one waits.
    let other = s.request("GET", "/other", None).await.unwrap();
    assert_eq!(other.body["path"], "/other");

    // Move the clock past the deadline; the daemon still holds its answer.
    tokio::time::pause();
    tokio::time::advance(limit).await;
    let timed_out = slow.await.unwrap();
    tokio::time::resume();
    assert!(matches!(timed_out, Err(Error::Timeout)), "{timed_out:?}");
    assert!(!s.ended(), "a timed out call ended the session");

    // The late reply comes and is dropped; later calls get their own replies.
    held.release.send(()).unwrap();
    held.answered.await.unwrap();
    let after = s.request("GET", "/after", None).await.unwrap();
    assert_eq!(after.body["path"], "/after");
    let seq = w.api.emit(json!("still streaming"));
    assert_eq!(next_seq(&mut rx).await, seq);
    assert!(!s.ended());
}
