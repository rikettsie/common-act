//! The CS removes an owner who no longer owns any lot.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_empty, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    cookie: String,
    app: Router,
    /// Sold lot 12 in 2025: owns nothing now.
    seller: Uuid,
    /// Owns lot 12 since the sale.
    buyer: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let seller = support::owner(db, community.id, "seller@example.test").await;
    let buyer = support::owner(db, community.id, "buyer@example.test").await;
    let flat = support::lot(db, community.id, "12", 420).await;
    support::ownership(
        db,
        community.id,
        flat,
        seller,
        "2020-01-01",
        Some("2025-06-01"),
    )
    .await;
    support::ownership(db, community.id, flat, buyer, "2025-06-01", None).await;
    let cs_lot = support::lot(db, community.id, "1", 100).await;
    support::ownership(db, community.id, cs_lot, cs, "2020-01-01", None).await;
    let cookie = sign_in(db, cs).await;
    Building {
        community,
        cookie,
        app: app(db),
        seller,
        buyer,
    }
}

impl Building {
    async fn remove(&self, membership: Uuid) -> Reply {
        post_empty(
            &self.app,
            "demo",
            &format!("/owners/{membership}/remove"),
            &self.cookie,
        )
        .await
    }
}

async fn status_of(db: &PgPool, membership: Uuid) -> String {
    sqlx::query_scalar("select status::text from memberships where id = $1")
        .bind(membership)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn former_owner_is_offered_for_removal_and_loses_access(db: PgPool) {
    let building = building(&db).await;
    let seller_session = sign_in(&db, building.seller).await;
    let page = get(&building.app, "demo", "/lots", Some(&building.cookie)).await;
    assert!(page.body.contains("Propriétaires sans lot"));
    assert!(
        page.body
            .contains(&format!("/owners/{}/remove", building.seller))
    );
    assert!(
        !page
            .body
            .contains(&format!("/owners/{}/remove", building.buyer))
    );

    let reply = building.remove(building.seller).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(status_of(&db, building.seller).await, "removed");
    let events: i64 =
        sqlx::query_scalar("select count(*) from community_events where kind = 'member_removed'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(events, 1);

    let home = get(&building.app, "demo", "/lots", Some(&seller_session)).await;
    assert_eq!(
        home.status,
        StatusCode::SEE_OTHER,
        "the session no longer works"
    );
    let revoked: i64 = sqlx::query_scalar(
        "select count(*) from sessions s join memberships m on m.user_id = s.user_id
         where m.id = $1 and s.revoked_at is null",
    )
    .bind(building.seller)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(revoked, 0);
}

#[sqlx::test]
async fn owner_who_still_owns_a_lot_cannot_be_removed(db: PgPool) {
    let building = building(&db).await;
    let reply = building.remove(building.buyer).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("possède encore un lot"));
    assert_eq!(status_of(&db, building.buyer).await, "active");
}

#[sqlx::test]
async fn cs_member_must_leave_the_cs_first(db: PgPool) {
    let building = building(&db).await;
    support::cs_mandate(&db, &building.community, building.seller)
        .await
        .unwrap();
    let page = get(&building.app, "demo", "/lots", Some(&building.cookie)).await;
    assert!(page.body.contains("fin à son mandat"));
    let reply = building.remove(building.seller).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(status_of(&db, building.seller).await, "active");
}

#[sqlx::test]
async fn declined_owner_cannot_be_removed(db: PgPool) {
    let building = building(&db).await;
    sqlx::query("update memberships set status = 'declined', do_not_contact = true where id = $1")
        .bind(building.seller)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        building.remove(building.seller).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(status_of(&db, building.seller).await, "declined");
}

#[sqlx::test]
async fn owner_outside_the_cs_cannot_remove(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.buyer).await;
    let reply = post_empty(
        &building.app,
        "demo",
        &format!("/owners/{}/remove", building.seller),
        &cookie,
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(status_of(&db, building.seller).await, "active");
}
