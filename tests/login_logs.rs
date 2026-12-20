//! Signing in logs no token, email address or session cookie. Alone in its
//! own test binary: `tracing` caches which log sites are listened to for the
//! whole process, so tests running in parallel without a subscriber would
//! silence this test's capture.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use axum::http::header::{HOST, ORIGIN, SET_COOKIE};
use common_act::app::{AppState, router};
use common_act::config::{BaseDomain, Config};
use common_act::jobs::runner::AppJobRunner;
use common_act::jobs::worker::{WorkerSettings, process_next};
use common_act::links::Links;
use common_act::mail::fake::FakeMailer;
use sqlx::PgPool;
use tower::ServiceExt;

#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

impl Write for CapturedLogs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn post(path: &str, form: &str) -> Request<Body> {
    Request::post(path)
        .header(HOST, "demo.localhost")
        .header(ORIGIN, "https://demo.localhost")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form.to_owned()))
        .unwrap()
}

#[sqlx::test]
async fn signing_in_logs_no_token_address_or_cookie(db: PgPool) {
    let logs = CapturedLogs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing::callsite::rebuild_interest_cache();

    let community = support::community(&db, "demo").await;
    support::owner(&db, community.id, "owner@demo.test").await;
    let config = Config::from_lookup(|name| {
        (name == "DATABASE_URL").then(|| "postgres://unused/none".to_owned())
    })
    .unwrap();
    let mailer = Arc::new(FakeMailer::default());
    let runner = Arc::new(AppJobRunner::new(
        db.clone(),
        Arc::clone(&mailer),
        Links::from_config(&config),
    ));
    let app = router(AppState::new(
        db.clone(),
        BaseDomain::parse("localhost").unwrap(),
    ));

    app.clone()
        .oneshot(post("/login", "email=owner@demo.test"))
        .await
        .unwrap();
    while process_next(&db, &runner, "test", &WorkerSettings::default())
        .await
        .unwrap()
    {}
    let text = mailer.sent().pop().unwrap().text;
    let start = text.find("/login/link/").unwrap() + "/login/link/".len();
    let token = text[start..start + 64].to_owned();
    let reply = app
        .oneshot(post(&format!("/login/link/{token}"), ""))
        .await
        .unwrap();
    let cookie = reply.headers()[SET_COOKIE].to_str().unwrap().to_owned();
    let session = cookie
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("ca_session=")
        .to_owned();

    let logged = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        logged.contains("member signed in"),
        "the flow was logged: {logged}"
    );
    for secret in [token.as_str(), session.as_str(), "owner@demo.test"] {
        assert!(!logged.contains(secret), "{secret} leaked into the logs");
    }
}
