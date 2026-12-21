//! Request logs show the route pattern, never the real path or query string:
//! links sent by email carry secret tokens in their URL.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use common_act::app::{AppState, router};
use common_act::config::BaseDomain;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

/// Collects everything the log subscriber writes.
#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

impl CapturedLogs {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for CapturedLogs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn request_logs_never_contain_the_url_path_or_query() {
    let logs = CapturedLogs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let db = PgPoolOptions::new()
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    // An unknown address, and the vote and Syndic links, whose paths are
    // secrets.
    for path in [
        "/nowhere/SECRET-PATH-TOKEN?token=SECRET-QUERY-TOKEN",
        "/vote/SECRET-PATH-TOKEN?token=SECRET-QUERY-TOKEN",
        "/syndic/SECRET-PATH-TOKEN?action=SECRET-QUERY",
    ] {
        router(AppState::new(db.clone(), localhost()))
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
    }

    let text = logs.text();
    assert!(
        text.contains("<unmatched>"),
        "the unknown address was not logged: {text}"
    );
    assert!(
        text.contains("route=\"/vote/{token}\""),
        "the vote link was not logged by its route: {text}"
    );
    assert!(
        text.contains("route=\"/syndic/{token}\""),
        "the Syndic link was not logged by its route: {text}"
    );
    assert!(
        !text.contains("SECRET"),
        "a token leaked into the logs: {text}"
    );
}

fn localhost() -> BaseDomain {
    BaseDomain::parse("localhost").unwrap()
}
