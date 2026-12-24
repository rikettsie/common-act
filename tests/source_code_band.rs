//! The « Code source sur GitHub » band (0049), shown on every page once
//! SOURCE_CODE_URL is set. In a binary of its own: the URL is set once per
//! process.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use sqlx::PgPool;
use support::web::{app, get};

#[sqlx::test]
async fn the_band_links_to_the_source_code_once_set(db: PgPool) {
    common_act::app::set_source_code_url(Some("https://github.com/example/common-act".to_owned()));
    support::community(&db, "demo").await;
    let page = get(&app(&db), "demo", "/login", None).await;
    assert!(
        page.body
            .contains("href=\"https://github.com/example/common-act\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("Code source sur GitHub ★"));
}

#[sqlx::test]
async fn the_home_page_says_libre_once_the_source_is_published(db: PgPool) {
    common_act::app::set_source_code_url(Some("https://github.com/example/common-act".to_owned()));
    let (_, body) = bare_home(&db).await;
    assert!(body.contains("L'outil libre des copropriétaires"), "{body}");
}

/// `GET /` on the bare domain `localhost`.
async fn bare_home(db: &PgPool) -> (axum::http::StatusCode, String) {
    use axum::body::Body;
    use axum::http::Request;
    use axum::http::header::HOST;
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let response = app(db)
        .oneshot(
            Request::builder()
                .uri("/")
                .header(HOST, "localhost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}
