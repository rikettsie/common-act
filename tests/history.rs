//! The community's history page, for the CS.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{app, get, post_form, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    app: Router,
    cs: Uuid,
    cookie: String,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    sqlx::query("update users set first_name = 'Claire', last_name = 'Syndicale' where email = 'cs@example.test'")
        .execute(db)
        .await
        .unwrap();
    support::cs_mandate(db, &community, cs).await.unwrap();
    let cookie = sign_in(db, cs).await;
    Building {
        community,
        app: app(db),
        cs,
        cookie,
    }
}

#[sqlx::test]
async fn changes_appear_as_sentences_with_their_author(db: PgPool) {
    let building = building(&db).await;
    post_form(
        &building.app,
        "demo",
        "/settings/identity",
        &building.cookie,
        &[
            ("name", "Résidence Démo"),
            ("address", ""),
            ("welcome_text", ""),
            ("syndic_name", ""),
        ],
    )
    .await;
    let lot = support::lot(&db, building.community.id, "12", 420).await;
    post_form(
        &building.app,
        "demo",
        &format!("/lots/{lot}/tantiemes"),
        &building.cookie,
        &[("tantiemes", "410")],
    )
    .await;
    post_form(
        &building.app,
        "demo",
        &format!("/lots/{lot}/owner"),
        &building.cookie,
        &[
            ("date", "2025-06-15"),
            ("owner", &building.cs.to_string()),
            ("last_name", ""),
            ("first_name", ""),
            ("email", ""),
        ],
    )
    .await;

    let page = get(&building.app, "demo", "/history", Some(&building.cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    let body = &page.body;
    assert!(
        body.contains("Nom de la copropriété : « demo » → « Résidence Démo »"),
        "{body}"
    );
    assert!(body.contains("Tantièmes du lot 12 : 420 → 410"));
    assert!(body.contains("Lot 12 attribué à Claire Syndicale à compter du 15/06/2025"));
    assert!(
        body.contains("<td data-label=\"Par\">Claire Syndicale</td>"),
        "the author"
    );
    let newest = body.find("attribué à").unwrap();
    let oldest = body.find("Nom de la copropriété").unwrap();
    assert!(newest < oldest, "newest first");
}

#[sqlx::test]
async fn names_are_looked_up_and_anonymized_accounts_hidden(db: PgPool) {
    let building = building(&db).await;
    let alice = support::owner(&db, building.community.id, "alice@example.test").await;
    for (kind, member) in [("member_invited", alice), ("member_joined", alice)] {
        sqlx::query(
            "insert into community_events (community_id, actor_kind, actor_user_id, kind, data)
             select $1, 'member', user_id, $2, jsonb_build_object('membership_id', $3::text)
             from memberships where id = $4",
        )
        .bind(building.community.id)
        .bind(kind)
        .bind(member)
        .bind(building.cs)
        .execute(&db)
        .await
        .unwrap();
    }
    sqlx::query(
        "update users set email = null, first_name = null, last_name = null, anonymized_at = now()
         where id = (select user_id from memberships where id = $1)",
    )
    .bind(alice)
    .execute(&db)
    .await
    .unwrap();
    let page = get(&building.app, "demo", "/history", Some(&building.cookie)).await;
    assert!(
        page.body
            .contains("Invitation envoyée à Ancien copropriétaire"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("alice"));
}

#[sqlx::test]
async fn history_is_paginated_by_a_hundred(db: PgPool) {
    let building = building(&db).await;
    sqlx::query(
        "insert into community_events (community_id, actor_kind, kind, data)
         select $1, 'system', 'setting_changed', jsonb_build_object('field', 'address', 'old', '', 'new', n::text)
         from generate_series(1, 105) n",
    )
    .bind(building.community.id)
    .execute(&db)
    .await
    .unwrap();
    let first = get(&building.app, "demo", "/history", Some(&building.cookie)).await;
    assert_eq!(
        first.body.matches("<tr><td data-label=\"Date\">").count(),
        100
    );
    assert!(first.body.contains("« 105 »"));
    let start = first.body.find("/history?before=").unwrap();
    let link: String = first.body[start..]
        .chars()
        .take_while(|c| *c != '"')
        .collect();
    let second = get(&building.app, "demo", &link, Some(&building.cookie)).await;
    assert_eq!(
        second.body.matches("<tr><td data-label=\"Date\">").count(),
        5
    );
    assert!(second.body.contains("« 1 »"));
    assert!(!second.body.contains("before="));
}

#[sqlx::test]
async fn another_community_s_events_are_not_shown(db: PgPool) {
    let building = building(&db).await;
    let elsewhere = support::community(&db, "autre").await;
    sqlx::query(
        "insert into community_events (community_id, actor_kind, kind, data)
         values ($1, 'system', 'lot_removed', '{\"number\": \"99\"}')",
    )
    .bind(elsewhere.id)
    .execute(&db)
    .await
    .unwrap();
    let page = get(&building.app, "demo", "/history", Some(&building.cookie)).await;
    assert!(!page.body.contains("Lot 99"));
}

#[sqlx::test]
async fn only_the_cs_reads_the_history(db: PgPool) {
    let building = building(&db).await;
    let owner = support::owner(&db, building.community.id, "owner@example.test").await;
    let cookie = sign_in(&db, owner).await;
    assert_eq!(
        get(&building.app, "demo", "/history", Some(&cookie))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
}
