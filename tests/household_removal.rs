//! Cancelling or removing a co-member, and the cascade when the owner goes.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_empty, post_form, send, send_queued_emails, sign_in};
use uuid::Uuid;

struct Household {
    community: support::Community,
    app: Router,
    owner: Uuid,
    cookie: String,
}

async fn household(db: &PgPool) -> Household {
    let community = support::community(db, "demo").await;
    let owner = support::owner(db, community.id, "alice@example.test").await;
    let flat = support::lot(db, community.id, "12", 420).await;
    support::ownership(db, community.id, flat, owner, "2020-01-01", None).await;
    let cookie = sign_in(db, owner).await;
    Household {
        community,
        app: app(db),
        owner,
        cookie,
    }
}

impl Household {
    async fn invite_bob(&self) -> Reply {
        post_form(
            &self.app,
            "demo",
            "/household/co-member",
            &self.cookie,
            &[
                ("first_name", "Bob"),
                ("last_name", "Martin"),
                ("email", "bob@example.test"),
            ],
        )
        .await
    }

    async fn remove(&self) -> Reply {
        post_empty(
            &self.app,
            "demo",
            "/household/co-member/remove",
            &self.cookie,
        )
        .await
    }
}

fn token_in(text: &str) -> String {
    let marker = "/invitation/";
    let start = text.find(marker).unwrap() + marker.len();
    text[start..start + 64].to_owned()
}

async fn bob(db: &PgPool) -> (Uuid, String) {
    sqlx::query_as(
        "select m.id, m.status::text from memberships m join users u on u.id = m.user_id
         where u.email = 'bob@example.test'",
    )
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn cancelled_invitation_link_stops_working_and_bob_can_be_invited_again(db: PgPool) {
    let household = household(&db).await;
    household.invite_bob().await;
    let first = token_in(&send_queued_emails(&db).await.pop().unwrap().text);
    let (membership, _) = bob(&db).await;

    let reply = household.remove().await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(bob(&db).await.1, "removed");
    let join = get(
        &household.app,
        "demo",
        &format!("/invitation/{first}"),
        None,
    )
    .await;
    assert_eq!(join.status, StatusCode::NOT_FOUND);

    assert_eq!(household.invite_bob().await.status, StatusCode::SEE_OTHER);
    assert_eq!(
        bob(&db).await,
        (membership, "invited".to_owned()),
        "the same membership is reused"
    );
    let second = token_in(&send_queued_emails(&db).await.pop().unwrap().text);
    let accept = send(
        &household.app,
        "POST",
        "demo",
        &format!("/invitation/{second}"),
        None,
        Some((
            "application/x-www-form-urlencoded",
            b"privacy_read=yes".to_vec(),
        )),
    )
    .await;
    assert_eq!(accept.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn removed_co_member_loses_access_at_once(db: PgPool) {
    let household = household(&db).await;
    let partner = support::co_member(
        &db,
        household.community.id,
        household.owner,
        "bob@example.test",
    )
    .await;
    let partner_cookie = sign_in(&db, partner).await;
    assert_eq!(
        get(&household.app, "demo", "/household", Some(&partner_cookie))
            .await
            .status,
        StatusCode::OK
    );
    household.remove().await;
    assert_eq!(bob(&db).await.1, "removed");
    let after = get(&household.app, "demo", "/household", Some(&partner_cookie)).await;
    assert_eq!(
        after.status,
        StatusCode::SEE_OTHER,
        "sent to the login page"
    );
    let events: i64 = sqlx::query_scalar(
        "select count(*) from community_events where kind = 'co_member_removed'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(events, 1);
}

#[sqlx::test]
async fn nothing_to_remove_is_not_found(db: PgPool) {
    let household = household(&db).await;
    assert_eq!(household.remove().await.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn co_member_cannot_remove_themselves_here(db: PgPool) {
    let household = household(&db).await;
    let partner = support::co_member(
        &db,
        household.community.id,
        household.owner,
        "bob@example.test",
    )
    .await;
    let cookie = sign_in(&db, partner).await;
    let reply = post_empty(
        &household.app,
        "demo",
        "/household/co-member/remove",
        &cookie,
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(bob(&db).await.1, "active");
}

#[sqlx::test]
async fn removing_the_owner_removes_their_co_member(db: PgPool) {
    let household = household(&db).await;
    let partner = support::co_member(
        &db,
        household.community.id,
        household.owner,
        "bob@example.test",
    )
    .await;
    let partner_cookie = sign_in(&db, partner).await;
    let cs = support::owner(&db, household.community.id, "cs@example.test").await;
    support::cs_mandate(&db, &household.community, cs)
        .await
        .unwrap();
    let cs_cookie = sign_in(&db, cs).await;

    let lots = get(&household.app, "demo", "/lots", Some(&cs_cookie)).await;
    assert!(lots.body.contains("inscrit, + co-membre"));

    sqlx::query("update lot_ownerships set valid_during = tstzrange(lower(valid_during), now())")
        .execute(&db)
        .await
        .unwrap();
    let reply = post_empty(
        &household.app,
        "demo",
        &format!("/owners/{}/remove", household.owner),
        &cs_cookie,
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(bob(&db).await.1, "removed");
    let after = get(&household.app, "demo", "/household", Some(&partner_cookie)).await;
    assert_eq!(after.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn a_co_member_on_the_cs_stays_until_their_mandate_ends(db: PgPool) {
    let household = household(&db).await;
    let partner = support::co_member(
        &db,
        household.community.id,
        household.owner,
        "bob@example.test",
    )
    .await;
    support::cs_mandate(&db, &household.community, partner)
        .await
        .unwrap();

    let reply = household.remove().await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("membre du conseil syndical"));
    assert_eq!(bob(&db).await.1, "active");

    sqlx::query("update lot_ownerships set valid_during = tstzrange(lower(valid_during), now())")
        .execute(&db)
        .await
        .unwrap();
    let cs_cookie = sign_in(&db, partner).await;
    let owner_removal = post_empty(
        &household.app,
        "demo",
        &format!("/owners/{}/remove", household.owner),
        &cs_cookie,
    )
    .await;
    assert_eq!(owner_removal.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        owner_removal
            .body
            .contains("Le co-membre de ce propriétaire est membre du conseil syndical")
    );
    assert_eq!(bob(&db).await.1, "active");
}
