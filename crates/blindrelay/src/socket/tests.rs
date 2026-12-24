use super::*;
use tokio::io::{DuplexStream, duplex};
use tokio_tungstenite::tungstenite::protocol::Role;

type Wire = WebSocketStream<DuplexStream>;

async fn sockets() -> (Socket<Wire, Message>, Wire) {
    let (a, b) = duplex(4096);
    let ws = Wire::from_raw_socket(a, Role::Client, None).await;
    let peer = Wire::from_raw_socket(b, Role::Server, None).await;
    (
        Socket::new(
            ws,
            || Message::Ping(Default::default()),
            Keepalive::default(),
        ),
        peer,
    )
}

#[tokio::test(start_paused = true)]
async fn pongs_keep_an_idle_link_alive() {
    let (mut ws, mut peer) = sockets().await;
    let start = Instant::now();
    let respond = async {
        for _ in 0..4 {
            assert!(matches!(peer.next().await, Some(Ok(Message::Ping(_)))));
            peer.flush().await.unwrap();
        }
    };
    let read = async {
        for _ in 0..4 {
            assert!(matches!(ws.recv().await, Ok(Message::Pong(_))));
        }
    };
    tokio::join!(read, respond);
    assert!(start.elapsed() > Keepalive::default().idle);
}

#[tokio::test(start_paused = true)]
async fn outgoing_traffic_does_not_hide_a_silent_peer() {
    let (mut ws, _silent) = sockets().await;
    let start = Instant::now();
    loop {
        match timeout(Duration::from_secs(4), ws.recv()).await {
            Err(_) => ws.send(Message::Binary(Default::default())).await.unwrap(),
            Ok(Err(Error::Timeout)) => break,
            other => panic!("unexpected read {other:?}"),
        }
    }
    assert_eq!(start.elapsed(), Keepalive::default().idle);
}

#[tokio::test(start_paused = true)]
async fn stalled_websocket_upgrade_times_out() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let start = Instant::now();
    assert!(matches!(
        connect(url, Keepalive::default()).await,
        Err(Error::Timeout)
    ));
    assert_eq!(start.elapsed(), CONNECT);
}
