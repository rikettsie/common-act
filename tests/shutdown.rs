//! The server stops when shutdown is requested.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use std::time::Duration;

use common_act::app::{AppState, router};
use common_act::config::BaseDomain;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn server_stops_when_shutdown_is_requested() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shutdown = CancellationToken::new();
    let db = PgPoolOptions::new()
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let server = tokio::spawn(common_act::app::serve(
        listener,
        router(AppState {
            db,
            base_domain: localhost(),
        }),
        shutdown.clone(),
    ));

    shutdown.cancel();

    let result = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("server did not stop within 5 seconds")
        .unwrap();
    assert!(result.is_ok());
}

fn localhost() -> BaseDomain {
    BaseDomain::parse("localhost").unwrap()
}
