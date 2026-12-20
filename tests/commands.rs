//! The `migrate` and `healthcheck` building blocks used by the binary's commands.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use common_act::app::{AppState, router};
use common_act::config::BaseDomain;
use common_act::healthcheck::HealthcheckError;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[sqlx::test(migrations = false)]
async fn migrate_creates_the_schema_on_an_empty_database(db: PgPool) {
    common_act::database::migrate(&db).await.unwrap();
    let tables: i64 = sqlx::query_scalar(
        "select count(*) from information_schema.tables
         where table_schema = 'public' and table_name = 'subjects'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(tables, 1);
}

#[sqlx::test]
async fn migrate_is_a_no_op_on_an_up_to_date_database(db: PgPool) {
    assert!(common_act::database::migrate(&db).await.is_ok());
}

#[sqlx::test]
async fn healthcheck_passes_against_a_healthy_server(db: PgPool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let server = tokio::spawn(common_act::app::serve(
        listener,
        router(AppState {
            db,
            base_domain: localhost(),
        }),
        shutdown.clone(),
    ));

    let result = tokio::task::spawn_blocking(move || common_act::healthcheck::check(addr))
        .await
        .unwrap();

    shutdown.cancel();
    server.await.unwrap().unwrap();
    assert!(result.is_ok());
}

#[test]
fn healthcheck_fails_when_nothing_listens() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    assert!(common_act::healthcheck::check(addr).is_err());
}

/// Starts a server on a free local port and returns its address and a stop handle.
async fn start_server(db: PgPool) -> (std::net::SocketAddr, CancellationToken) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    tokio::spawn(common_act::app::serve(
        listener,
        router(AppState {
            db,
            base_domain: localhost(),
        }),
        shutdown.clone(),
    ));
    (addr, shutdown)
}

#[tokio::test]
async fn healthcheck_reports_an_unhealthy_server() {
    let unreachable_db = PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let (addr, shutdown) = start_server(unreachable_db).await;

    let result = tokio::task::spawn_blocking(move || common_act::healthcheck::check(addr))
        .await
        .unwrap();
    shutdown.cancel();

    assert!(
        matches!(result, Err(HealthcheckError::Unhealthy(_))),
        "{result:?}"
    );
}

#[sqlx::test]
async fn healthcheck_reaches_a_wildcard_bind_address_through_loopback(db: PgPool) {
    let (addr, shutdown) = start_server(db).await;
    let wildcard: std::net::SocketAddr = format!("0.0.0.0:{}", addr.port()).parse().unwrap();

    let result = tokio::task::spawn_blocking(move || common_act::healthcheck::check(wildcard))
        .await
        .unwrap();
    shutdown.cancel();

    assert!(result.is_ok(), "{result:?}");
}

fn localhost() -> BaseDomain {
    BaseDomain::parse("localhost").unwrap()
}
