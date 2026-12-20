//! The health endpoint reports whether the server and its database are up.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common_act::app::{AppState, router};
use common_act::config::BaseDomain;
use http_body_util::BodyExt;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

async fn get_health(state: AppState) -> (StatusCode, String) {
    let response = router(state)
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[sqlx::test]
async fn health_reports_ok_with_the_app_version(db: PgPool) {
    let (status, body) = get_health(AppState {
        db,
        base_domain: localhost(),
    })
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, format!("ok {}", env!("CARGO_PKG_VERSION")));
}

#[tokio::test]
async fn health_reports_unavailable_when_the_database_is_unreachable() {
    let unreachable = PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let (status, _) = get_health(AppState {
        db: unreachable,
        base_domain: localhost(),
    })
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

fn localhost() -> BaseDomain {
    BaseDomain::parse("localhost").unwrap()
}
