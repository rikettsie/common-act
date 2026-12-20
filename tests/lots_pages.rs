//! The CS's lot pages: who may see them, and what they show.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{app, get, sign_in};

#[sqlx::test]
async fn visitor_is_sent_to_the_login_page(db: PgPool) {
    support::community(&db, "demo").await;
    let reply = get(&app(&db), "demo", "/lots", None).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/login"));
}

#[sqlx::test]
async fn owner_outside_the_cs_is_refused(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let owner = support::owner(&db, community.id, "owner@demo.test").await;
    let cookie = sign_in(&db, owner).await;
    let reply = get(&app(&db), "demo", "/lots", Some(&cookie)).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn cs_member_whose_mandate_ended_is_refused(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let former = support::owner(&db, community.id, "former@demo.test").await;
    support::cs_mandate(&db, &community, former).await.unwrap();
    sqlx::query("update cs_mandates set ended_on = current_date where membership_id = $1")
        .bind(former)
        .execute(&db)
        .await
        .unwrap();
    let cookie = sign_in(&db, former).await;
    let reply = get(&app(&db), "demo", "/lots", Some(&cookie)).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn cs_member_of_another_community_is_not_signed_in_here(db: PgPool) {
    let demo = support::community(&db, "demo").await;
    support::community(&db, "autre").await;
    let member = support::owner(&db, demo.id, "cs@demo.test").await;
    support::cs_mandate(&db, &demo, member).await.unwrap();
    let cookie = sign_in(&db, member).await;
    let reply = get(&app(&db), "autre", "/lots", Some(&cookie)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/login"));
}

#[sqlx::test]
async fn cs_member_sees_lots_owners_and_total(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let member = support::owner(&db, community.id, "cs@demo.test").await;
    support::cs_mandate(&db, &community, member).await.unwrap();
    let owner = support::owner(&db, community.id, "owner@demo.test").await;
    let flat = support::lot(&db, community.id, "10", 420).await;
    let cellar = support::lot(&db, community.id, "2", 15).await;
    support::lot(&db, community.id, "C3", 7).await;
    support::ownership(&db, community.id, flat, owner, "2020-01-01", None).await;
    support::ownership(&db, community.id, cellar, owner, "2020-01-01", None).await;

    let cookie = sign_in(&db, member).await;
    let reply = get(&app(&db), "demo", "/lots", Some(&cookie)).await;

    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.body.contains("Total : 442 tantièmes"),
        "{}",
        reply.body
    );
    assert!(reply.body.contains("sans propriétaire"));
    assert!(
        reply.body.contains("<td data-label=\"Lots\">2, 10</td>"),
        "natural order of lots"
    );
    assert!(
        reply.body.contains("<td data-label=\"Tantièmes\">435</td>"),
        "the owner's weight"
    );
}

#[sqlx::test]
async fn community_without_lots_says_so(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let member = support::owner(&db, community.id, "cs@demo.test").await;
    support::cs_mandate(&db, &community, member).await.unwrap();
    let cookie = sign_in(&db, member).await;
    let reply = get(&app(&db), "demo", "/lots", Some(&cookie)).await;
    assert!(reply.body.contains("Aucun lot"));
}
