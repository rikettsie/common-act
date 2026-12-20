//! The server stops when shutdown is requested.

use std::time::Duration;

use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn server_stops_when_shutdown_is_requested() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shutdown = CancellationToken::new();
    let server = tokio::spawn(common_act::app::serve(
        listener,
        common_act::app::router(),
        shutdown.clone(),
    ));

    shutdown.cancel();

    let result = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("server did not stop within 5 seconds")
        .unwrap();
    assert!(result.is_ok());
}
