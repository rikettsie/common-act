//! Every response carries the security headers, and no template relies on
//! inline scripts or styles that the content security policy would block.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::body::Body;
use axum::http::header::{
    CONTENT_SECURITY_POLICY, HOST, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, Request, StatusCode};
use sqlx::PgPool;
use support::web::app;
use tower::ServiceExt;

async fn headers(db: &PgPool, host: &str, path: &str) -> (StatusCode, HeaderMap) {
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
    (response.status(), response.headers().clone())
}

fn assert_secured(headers: &HeaderMap) {
    let csp = headers
        .get(CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    for directive in [
        "default-src 'self'",
        "script-src 'self'",
        "style-src 'self'",
        "frame-ancestors 'none'",
    ] {
        assert!(csp.contains(directive), "{directive} missing from {csp}");
    }
    assert!(!csp.contains("unsafe-inline"));
    assert_eq!(headers.get(REFERRER_POLICY).unwrap(), "no-referrer");
    assert_eq!(headers.get(X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff");
    assert_eq!(headers.get(X_FRAME_OPTIONS).unwrap(), "DENY");
}

#[sqlx::test]
async fn pages_and_errors_carry_the_security_headers(db: PgPool) {
    support::community(&db, "demo").await;
    for (host, path, status) in [
        ("demo.localhost", "/", StatusCode::OK),
        ("demo.localhost", "/login", StatusCode::OK),
        ("demo.localhost", "/nothing-here", StatusCode::NOT_FOUND),
        ("unknown.example", "/", StatusCode::NOT_FOUND),
        ("localhost", "/health", StatusCode::OK),
    ] {
        let (actual, headers) = headers(&db, host, path).await;
        assert_eq!(actual, status, "{host}{path}");
        assert_secured(&headers);
    }
}

#[test]
fn no_page_template_has_inline_script_or_style() {
    let mut offenders = Vec::new();
    let mut directories = vec![std::path::PathBuf::from("templates")];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                // Emails are not web pages: their HTML needs inline styles.
                if path.file_name().is_some_and(|name| name != "email") {
                    directories.push(path);
                }
            } else if path
                .extension()
                .is_some_and(|extension| extension == "html")
            {
                let text = std::fs::read_to_string(&path).unwrap();
                let inline_script = text
                    .match_indices("<script")
                    .any(|(at, _)| !text[at..].split('>').next().unwrap_or("").contains(" src="));
                if text.contains("style=") || text.contains("<style") || inline_script {
                    offenders.push(path.display().to_string());
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "inline script or style in {offenders:?}"
    );
}

/// What a browser sends for a form when the referrer policy hides the
/// origin: the login form must still go through.
#[sqlx::test]
async fn a_form_sent_with_a_null_origin_by_the_same_site_goes_through(db: PgPool) {
    support::community(&db, "demo").await;
    let send = |fetch_site: &'static str| {
        let db = db.clone();
        async move {
            app(&db)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/login")
                        .header(HOST, "demo.localhost")
                        .header("origin", "null")
                        .header("sec-fetch-site", fetch_site)
                        .header("content-type", "application/x-www-form-urlencoded")
                        .body(Body::from("email=owner%40example.test"))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(send("same-origin").await, StatusCode::OK);
    assert_eq!(send("cross-site").await, StatusCode::FORBIDDEN);
}
