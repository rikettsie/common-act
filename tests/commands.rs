//! The `migrate` and `healthcheck` building blocks used by the binary's commands.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use common_act::app::{AppState, router};
use sqlx::PgPool;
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
        router(AppState { db }),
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
