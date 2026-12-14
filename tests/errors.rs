//! Unexpected errors are shown as a generic French page, without details.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use common_act::error::AppError;
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn failing_handler() -> Result<(), AppError> {
    Err(AppError::internal("database password is hunter2"))
}

#[tokio::test]
async fn internal_error_shows_a_generic_french_page_without_details() {
    let router = Router::new().route("/fail", get(failing_handler));

    let response = router
        .oneshot(Request::get("/fail").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("Une erreur est survenue"));
    assert!(!body.contains("hunter2"));
}
