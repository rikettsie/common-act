//! A welcome beside the login form and on a community's home for a visitor
//! (0049): what members can do there, the CS's welcome text, and two lines
//! of reassurance.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{app, get, sign_in};

async fn community_with_welcome(db: &PgPool) -> support::Community {
    let community = support::community(db, "demo").await;
    sqlx::query(
        "update communities set welcome_text = 'Bonjour à tous les voisins.' where id = $1",
    )
    .bind(community.id)
    .execute(db)
    .await
    .unwrap();
    community
}

#[sqlx::test]
async fn the_login_page_welcomes_and_reassures(db: PgPool) {
    community_with_welcome(&db).await;
    let page = get(&app(&db), "demo", "/login", None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("<h2 id=\"welcome-title\">Bonjour à tous les voisins.</h2>"),
        "the CS's welcome text is the title: {}",
        page.body
    );
    assert!(
        !page.body.contains("Bienvenue dans l'espace"),
        "no second welcome"
    );
    for expected in [
        "Proposez",
        "votez",
        "Suivez</strong> avec le conseil syndical ce qui est transmis au Syndic",
        "valable 15 minutes",
        "ni publicité, ni pistage",
    ] {
        assert!(
            page.body.contains(expected),
            "missing « {expected} »: {}",
            page.body
        );
    }
}

#[sqlx::test]
async fn a_visitor_sees_the_welcome_on_the_community_home(db: PgPool) {
    let community = community_with_welcome(&db).await;
    let visitor = get(&app(&db), "demo", "/", None).await;
    assert!(visitor.body.contains("welcome-panel"));
    assert!(visitor.body.contains("href=\"/login\""));

    let member = support::owner(&db, community.id, "alice@example.test").await;
    let cookie = sign_in(&db, member).await;
    let signed_in = get(&app(&db), "demo", "/", Some(&cookie)).await;
    assert!(!signed_in.body.contains("welcome-panel"));
    assert!(signed_in.body.contains("Bonjour à tous les voisins."));
}

#[sqlx::test]
async fn without_a_welcome_text_the_panel_has_a_generic_title(db: PgPool) {
    support::community(&db, "demo").await;
    let page = get(&app(&db), "demo", "/login", None).await;
    assert!(
        page.body.contains("Bienvenue dans l'espace de demo"),
        "{}",
        page.body
    );
}
