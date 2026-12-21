//! The stylesheet and fonts, served from the binary under a versioned path.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HOST};
use axum::http::{Request, StatusCode};
use common_act::app::APP_VERSION;
use sqlx::PgPool;
use support::web::app;
use tower::ServiceExt;

async fn fetch(
    db: &PgPool,
    host: &str,
    path: &str,
) -> (StatusCode, Option<String>, Option<String>, usize) {
    let response = app(db)
        .oneshot(
            Request::builder()
                .uri(path)
                .header(HOST, host)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let header = |name| {
        response
            .headers()
            .get(name)
            .map(|value: &axum::http::HeaderValue| value.to_str().unwrap().to_owned())
    };
    let (status, content_type, cache) = (
        response.status(),
        header(CONTENT_TYPE),
        header(CACHE_CONTROL),
    );
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    (status, content_type, cache, body.len())
}

#[sqlx::test]
async fn stylesheet_is_served_with_a_long_cache(db: PgPool) {
    support::community(&db, "demo").await;
    let (status, content_type, cache, size) = fetch(
        &db,
        "demo.localhost",
        &format!("/static/{APP_VERSION}/app.css"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type.as_deref(), Some("text/css; charset=utf-8"));
    assert_eq!(
        cache.as_deref(),
        Some("public, max-age=31536000, immutable")
    );
    assert!(size > 0);
}

#[sqlx::test]
async fn the_heading_font_is_served_as_woff2(db: PgPool) {
    for font in ["lexend-600.woff2"] {
        let (status, content_type, _, size) = fetch(
            &db,
            "localhost",
            &format!("/static/{APP_VERSION}/fonts/{font}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{font}");
        assert_eq!(content_type.as_deref(), Some("font/woff2"));
        assert!(size > 1000);
    }
}

#[sqlx::test]
async fn files_are_served_on_any_host_even_unknown(db: PgPool) {
    let (status, ..) = fetch(
        &db,
        "nowhere.example",
        &format!("/static/{APP_VERSION}/app.css"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test]
async fn another_version_or_an_unknown_file_is_not_found(db: PgPool) {
    for path in [
        "/static/0.0.0-old/app.css".to_owned(),
        format!("/static/{APP_VERSION}/secret.txt"),
        format!("/static/{APP_VERSION}/fonts/OFL-lexend.txt"),
        format!("/static/{APP_VERSION}/../Cargo.toml"),
    ] {
        let (status, ..) = fetch(&db, "localhost", &path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[sqlx::test]
async fn htmx_is_served_from_our_own_domain(db: PgPool) {
    let (status, content_type, cache, size) = fetch(
        &db,
        "localhost",
        &format!("/static/{APP_VERSION}/js/htmx.min.js"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        content_type.as_deref(),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(
        cache.as_deref(),
        Some("public, max-age=31536000, immutable")
    );
    assert!(size > 10_000);
}

#[sqlx::test]
async fn the_logo_and_tab_icons_are_served_as_images(db: PgPool) {
    for (file, expected_type) in [
        ("logo.svg", "image/svg+xml"),
        ("logo-dark.svg", "image/svg+xml"),
        ("logo-line.svg", "image/svg+xml"),
        ("favicon.svg", "image/svg+xml"),
        ("favicon-32.png", "image/png"),
        ("apple-touch-icon.png", "image/png"),
    ] {
        let (status, content_type, _, size) = fetch(
            &db,
            "localhost",
            &format!("/static/{APP_VERSION}/brand/{file}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{file}");
        assert_eq!(content_type.as_deref(), Some(expected_type), "{file}");
        assert!(size > 1000, "{file}");
    }
}
