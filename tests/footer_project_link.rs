//! The footer links the Common Act name and logo to the project's site,
//! for visitors and members alike, on every community page.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use sqlx::PgPool;
use support::web::{app, get, sign_in};

const PROJECT_LINK: &str = r#"<a class="project-link" href="https://commonact.fr""#;

#[sqlx::test]
async fn visitors_and_members_find_the_project_link_in_the_footer(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    let app = app(&db);

    let visitor = get(&app, "demo", "/login", None).await;
    assert!(visitor.body.contains(PROJECT_LINK), "{}", visitor.body);

    let member = get(&app, "demo", "/subjects", Some(&sign_in(&db, alice).await)).await;
    assert!(member.body.contains(PROJECT_LINK));
}
