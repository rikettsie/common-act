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
