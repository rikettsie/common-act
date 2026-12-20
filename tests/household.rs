//! The household page and inviting a co-member.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

struct Household {
    community: support::Community,
    app: Router,
    owner: Uuid,
    cookie: String,
}

/// Alice, active owner of lots 12 and C1, signed in.
async fn household(db: &PgPool) -> Household {
    let community = support::community(db, "demo").await;
    let owner = support::owner(db, community.id, "alice@example.test").await;
    sqlx::query("update users set first_name = 'Alice', last_name = 'Martin' where email = 'alice@example.test'")
        .execute(db)
        .await
        .unwrap();
    let flat = support::lot(db, community.id, "12", 420).await;
    let cellar = support::lot(db, community.id, "C1", 15).await;
    support::ownership(db, community.id, flat, owner, "2020-01-01", None).await;
    support::ownership(db, community.id, cellar, owner, "2020-01-01", None).await;
    let cookie = sign_in(db, owner).await;
    Household {
        community,
        app: app(db),
        owner,
        cookie,
    }
}

impl Household {
    async fn invite(&self, first_name: &str, last_name: &str, email: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            "/household/co-member",
            &self.cookie,
            &[
                ("first_name", first_name),
                ("last_name", last_name),
                ("email", email),
            ],
        )
        .await
    }
}

async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

#[sqlx::test]
async fn owner_sees_their_lots_and_can_add_a_co_member(db: PgPool) {
    let household = household(&db).await;
    let home = get(&household.app, "demo", "/", Some(&household.cookie)).await;
    assert!(home.body.contains("href=\"/household\""));
    let page = get(
        &household.app,
        "demo",
        "/household",
        Some(&household.cookie),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("435 tantièmes généraux"));
    assert!(page.body.contains("Lot C1 : 15 tantièmes"));
    assert!(page.body.contains("action=\"/household/co-member\""));
}

#[sqlx::test]
async fn visitor_is_sent_to_the_login_page(db: PgPool) {
    let household = household(&db).await;
    let reply = get(&household.app, "demo", "/household", None).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn syndic_has_no_household(db: PgPool) {
    let household = household(&db).await;
    let syndic = support::syndic(&db, household.community.id, "syndic@example.test").await;
    let cookie = sign_in(&db, syndic).await;
    let reply = get(&household.app, "demo", "/household", Some(&cookie)).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn inviting_a_co_member_sends_email_02_without_lots(db: PgPool) {
    let household = household(&db).await;
    let reply = household.invite("Bob", "Martin", "bob@example.test").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);

    let (role, status, owner): (String, String, Uuid) = sqlx::query_as(
        "select m.role::text, m.status::text, m.owner_membership_id from memberships m
         join users u on u.id = m.user_id where u.email = 'bob@example.test'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((role.as_str(), status.as_str()), ("co_member", "invited"));
    assert_eq!(owner, household.owner);
    assert_eq!(
        count(
            &db,
            "select count(*) from community_events where kind = 'co_member_added'"
        )
        .await,
        1
    );

    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    assert_eq!(emails[0].to.email.to_string(), "bob@example.test");
    assert_eq!(
        emails[0].subject,
        "Alice Martin vous invite sur common act (demo)"
    );
    assert!(
        emails[0]
            .text
            .contains("https://demo.localhost/invitation/")
    );
    assert!(!emails[0].text.contains("tantième"));

    let page = get(
        &household.app,
        "demo",
        "/household",
        Some(&household.cookie),
    )
    .await;
    assert!(page.body.contains("Bob Martin est invité"));
    assert!(!page.body.contains("action=\"/household/co-member\""));
}

#[sqlx::test]
async fn a_household_has_one_co_member_at_most(db: PgPool) {
    let household = household(&db).await;
    household.invite("Bob", "Martin", "bob@example.test").await;
    let reply = household
        .invite("Carla", "Martin", "carla@example.test")
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("déjà un co-membre"));
}

#[sqlx::test]
async fn a_member_of_the_community_cannot_be_a_co_member(db: PgPool) {
    let household = household(&db).await;
    support::owner(&db, household.community.id, "neighbour@example.test").await;
    let reply = household
        .invite("Nina", "Voisin", "Neighbour@example.test")
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("déjà membre de la copropriété"));
    assert_eq!(count(&db, "select count(*) from jobs").await, 0);
}

#[sqlx::test]
async fn an_address_that_said_it_is_not_them_cannot_be_added_again(db: PgPool) {
    let household = household(&db).await;
    household.invite("Bob", "Martin", "bob@example.test").await;
    sqlx::query(
        "update memberships set status = 'declined', do_not_contact = true
         where role = 'co_member'",
    )
    .execute(&db)
    .await
    .unwrap();
    let reply = household.invite("Bob", "Martin", "bob@example.test").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("déjà refusé une invitation"));
}

#[sqlx::test]
async fn invalid_form_lists_every_problem(db: PgPool) {
    let household = household(&db).await;
    let reply = household.invite("", "", "bob@").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    for message in [
        "Prénom manquant.",
        "Nom manquant.",
        "Adresse e-mail invalide",
    ] {
        assert!(reply.body.contains(message), "{message} missing");
    }
}

#[sqlx::test]
async fn existing_account_keeps_its_name(db: PgPool) {
    let household = household(&db).await;
    let elsewhere = support::community(&db, "autre").await;
    support::owner(&db, elsewhere.id, "bob@example.test").await;
    household
        .invite("Robert", "Autre", "bob@example.test")
        .await;
    let name: String =
        sqlx::query_scalar("select first_name from users where email = 'bob@example.test'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(name, "Test");
}

#[sqlx::test]
async fn invitations_are_limited_to_three_a_day(db: PgPool) {
    let household = household(&db).await;
    for n in 0..3 {
        household
            .invite("Bob", "Martin", &format!("bob{n}@example.test"))
            .await;
        // As the owner cancelling the pending invitation (commit 4 adds the button).
        sqlx::query("update memberships set status = 'removed', removed_at = now() where role = 'co_member' and status = 'invited'")
            .execute(&db)
            .await
            .unwrap();
    }
    let reply = household.invite("Bob", "Martin", "bob3@example.test").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("réessayez demain"));
    assert_eq!(count(&db, "select count(*) from jobs").await, 3);
}

#[sqlx::test]
async fn co_member_cannot_invite(db: PgPool) {
    let household = household(&db).await;
    let partner = support::co_member(
        &db,
        household.community.id,
        household.owner,
        "partner@example.test",
    )
    .await;
    let cookie = sign_in(&db, partner).await;
    let page = get(&household.app, "demo", "/household", Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("Vous êtes co-membre du foyer de Alice Martin")
    );
    let reply = post_form(
        &household.app,
        "demo",
        "/household/co-member",
        &cookie,
        &[
            ("first_name", "X"),
            ("last_name", "Y"),
            ("email", "x@example.test"),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}
