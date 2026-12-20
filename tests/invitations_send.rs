//! The CS invites owners; email 01 is sent with a link valid 14 days.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{app, get, post_empty, send_queued_emails, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    cookie: String,
    app: Router,
    /// Listed, owns lots 12 and C1.
    alice: Uuid,
}

async fn building(db: &PgPool, with_controller: bool) -> Building {
    let community = support::community(db, "demo").await;
    if with_controller {
        support::data_controller(db, community.id).await;
    }
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let alice = support::listed_owner(db, community.id, "alice@example.test").await;
    sqlx::query("update users set first_name = 'Alice', last_name = 'Martin' where email = 'alice@example.test'")
        .execute(db)
        .await
        .unwrap();
    let flat = support::lot(db, community.id, "12", 420).await;
    let cellar = support::lot(db, community.id, "C1", 15).await;
    support::ownership(db, community.id, flat, alice, "2020-01-01", None).await;
    support::ownership(db, community.id, cellar, alice, "2020-01-01", None).await;
    let cookie = sign_in(db, cs).await;
    Building {
        community,
        cookie,
        app: app(db),
        alice,
    }
}

async fn status_of(db: &PgPool, membership: Uuid) -> String {
    sqlx::query_scalar("select status::text from memberships where id = $1")
        .bind(membership)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

#[sqlx::test]
async fn inviting_an_owner_sends_email_01_with_their_lots(db: PgPool) {
    let building = building(&db, true).await;
    let reply = post_empty(
        &building.app,
        "demo",
        &format!("/owners/{}/invite", building.alice),
        &building.cookie,
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);

    assert_eq!(status_of(&db, building.alice).await, "invited");
    assert_eq!(
        count(&db, "select count(*) from memberships where invited_at is not null and invited_by is not null and status = 'invited'").await,
        1
    );
    assert_eq!(
        count(
            &db,
            "select count(*) from community_events where kind = 'member_invited'"
        )
        .await,
        1
    );

    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    let email = &emails[0];
    assert_eq!(email.to.email.to_string(), "alice@example.test");
    assert!(email.text.contains("Bonjour Alice Martin"));
    assert!(email.text.contains("Responsable : Paul Président"));
    assert!(email.text.contains("435 tantièmes généraux, lots 12, C1"));
    assert!(
        email.text.contains("http://demo.localhost/invitation/")
            || email.text.contains("https://demo.localhost/invitation/")
    );

    let marker = "/invitation/";
    let start = email.text.find(marker).unwrap() + marker.len();
    let token = &email.text[start..start + 64];
    let payloads: String = sqlx::query_scalar("select string_agg(payload::text, ' ') from jobs")
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(
        !payloads.contains(token),
        "the token never sits in the queue"
    );
    assert_eq!(
        count(&db, "select count(*) from tokens where purpose = 'invitation' and expires_at > now() + interval '13 days' and expires_at <= now() + interval '14 days'").await,
        1
    );
}

#[sqlx::test]
async fn inviting_everyone_skips_owners_who_cannot_be_invited(db: PgPool) {
    let building = building(&db, true).await;
    let id = building.community.id;
    let bob = support::listed_owner(&db, id, "bob@example.test").await;
    let bob_lot = support::lot(&db, id, "14", 300).await;
    support::ownership(&db, id, bob_lot, bob, "2020-01-01", None).await;
    let without_lot = support::listed_owner(&db, id, "nolot@example.test").await;
    let active = support::owner(&db, id, "active@example.test").await;
    let active_lot = support::lot(&db, id, "15", 100).await;
    support::ownership(&db, id, active_lot, active, "2020-01-01", None).await;

    let reply = post_empty(&building.app, "demo", "/owners/invite", &building.cookie).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(status_of(&db, building.alice).await, "invited");
    assert_eq!(status_of(&db, bob).await, "invited");
    assert_eq!(status_of(&db, without_lot).await, "listed");
    assert_eq!(status_of(&db, active).await, "active");

    let mut recipients: Vec<String> = send_queued_emails(&db)
        .await
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    recipients.sort();
    assert_eq!(recipients, ["alice@example.test", "bob@example.test"]);

    let again = post_empty(&building.app, "demo", "/owners/invite", &building.cookie).await;
    assert_eq!(again.status, StatusCode::SEE_OTHER);
    assert!(
        send_queued_emails(&db).await.is_empty(),
        "nobody is invited twice"
    );
}

#[sqlx::test]
async fn no_invitation_without_a_data_controller(db: PgPool) {
    let building = building(&db, false).await;
    let reply = post_empty(&building.app, "demo", "/owners/invite", &building.cookie).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Aucune invitation"), "{}", reply.body);
    assert_eq!(status_of(&db, building.alice).await, "listed");
    assert_eq!(count(&db, "select count(*) from jobs").await, 0);

    let page = get(&building.app, "demo", "/lots", Some(&building.cookie)).await;
    assert!(!page.body.contains("/owners/invite"), "no invite button");
}

#[sqlx::test]
async fn an_owner_is_invited_only_once(db: PgPool) {
    let building = building(&db, true).await;
    let path = format!("/owners/{}/invite", building.alice);
    post_empty(&building.app, "demo", &path, &building.cookie).await;
    let again = post_empty(&building.app, "demo", &path, &building.cookie).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert_eq!(count(&db, "select count(*) from jobs").await, 1);
}

#[sqlx::test]
async fn invitation_is_not_sent_if_the_owner_answered_meanwhile(db: PgPool) {
    let building = building(&db, true).await;
    post_empty(
        &building.app,
        "demo",
        &format!("/owners/{}/invite", building.alice),
        &building.cookie,
    )
    .await;
    sqlx::query("update memberships set status = 'active', joined_at = now() where id = $1")
        .bind(building.alice)
        .execute(&db)
        .await
        .unwrap();
    assert!(send_queued_emails(&db).await.is_empty());
}

#[sqlx::test]
async fn lots_page_shows_the_invitation_status(db: PgPool) {
    let building = building(&db, true).await;
    let before = get(&building.app, "demo", "/lots", Some(&building.cookie)).await;
    assert!(before.body.contains("invitation pas encore envoyée"));
    assert!(
        before
            .body
            .contains(&format!("/owners/{}/invite", building.alice))
    );
    post_empty(&building.app, "demo", "/owners/invite", &building.cookie).await;
    let after = get(&building.app, "demo", "/lots", Some(&building.cookie)).await;
    assert!(
        after.body.contains("invitation envoyée le "),
        "{}",
        after.body
    );
}

#[sqlx::test]
async fn owner_outside_the_cs_cannot_invite(db: PgPool) {
    let building = building(&db, true).await;
    let owner = support::owner(&db, building.community.id, "owner@example.test").await;
    let cookie = sign_in(&db, owner).await;
    let reply = post_empty(&building.app, "demo", "/owners/invite", &cookie).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(status_of(&db, building.alice).await, "listed");
}
